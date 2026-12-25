//! **Every order refusal of this bridge renders back to its words** (decision 0319): each [`RefusalFxcmOrder`] variant,
//! built at the edges its holes take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and its
//! `Display` is the sentence its `format!` wrote before it was typed, spelled out here.

use super::*;
use crate::transport::sys::{FxcmError, LoginFailureClass};
use vike_utility::errors::Declared;

/// Words a hole may carry: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] = ["", "{error} is {not} a hole", "a \"quoted\" name", "ЗАКАЗ ❌", "a\nb"];

/// The sentence `vike_bridge_core::rest::VenueRestRefusing` puts after its refusal on the cancel of an order an
/// earlier process placed.
const EARLIER: &str = "; this cancel was NOT sent, and an earlier process placed this order, so the venue may still hold it";

fn renders(refusal: &RefusalFxcmOrder, old: &str) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
    assert_eq!(refusal.to_string(), old, "{refusal:?}");
}

#[test]
fn every_session_refusal_opens_with_the_marker_and_its_cancel_is_the_shared_answers_words() {
    for error in WORDS {
        let e = || error.to_string();
        let down = format!("{}: {error}", crate::SESSION_UNAVAILABLE);
        renders(&RefusalFxcmOrder::SessionUnavailable { error: e() }, &down);
        renders(
            &RefusalFxcmOrder::SessionUnavailableCancel { error: e() },
            &format!("{down}{EARLIER}"),
        );
        let late = format!(
            "{down}; the session opened only after this command was sent, so it was not placed: send it again"
        );
        renders(&RefusalFxcmOrder::SessionOpenedLate { error: e() }, &late);
        renders(
            &RefusalFxcmOrder::SessionOpenedLateCancel { error: e() },
            &format!("{late}{EARLIER}"),
        );
    }
}

#[test]
fn every_cancel_and_modify_answer_renders_back_to_its_words() {
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &RefusalFxcmOrder::NoRestingOrder { order_client_id: w() },
            &format!(
                "no resting order for {words}: this bridge holds none under that id (never placed here, or already \
                 ended: filled, cancelled, or removed by the venue, as the other exit of a trade is when one of its \
                 exits fills)"
            ),
        );
        renders(
            &RefusalFxcmOrder::Unbuilt { order_client_id: w(), why: w() },
            &format!(
                "fxcm: {words} was placed before the gatewayhub restarted and may still rest at the venue, but what \
                 reaching it needs could not be rebuilt ({words}); this bridge cannot cancel or modify it: do it by \
                 hand in the FXCM platform"
            ),
        );
        renders(
            &RefusalFxcmOrder::RejectedAfterAccepting { words: w() },
            &format!(
                "fxcm: the venue rejected the order after accepting it (Orders table status R: {words})"
            ),
        );
    }
}

/// **A close's own ends render back to the words `crate::execution::close` wrote with `format!`**: the legs not sent
/// (`close_by_trade`), a leg the venue removed (`CloseTracker`'s miss), two of them joined, and a missed Close Limit whose
/// limit could not rest (`rest_missed`).
#[test]
fn every_close_end_renders_back_to_its_words() {
    use RefusalFxcmOrder as R;
    let failure = || Box::new(R::Native { code: -3, message: "gone".into() });
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &R::CloseTimeRanOut { trade_id: w(), more: 3 },
            &format!(
                "the time bound of one order ran out before trade {words} and 3 more were closed"
            ),
        );
        renders(
            &R::CloseAmountNotAFigure { units: i64::MAX, trade_id: w() },
            &format!("the amount {} of trade {words} is not a figure the shim takes", i64::MAX),
        );
        let e = FxcmError::Native { code: -3, message: "gone".into() };
        renders(
            &R::CloseLegUnknown { trade_id: w(), why: failure() },
            &format!(
                "trade {words}: the close was sent and its outcome is UNKNOWN ({e}); it may have happened"
            ),
        );
        renders(
            &R::CloseLegNotClosed { trade_id: w(), why: failure() },
            &format!("trade {words} was not closed: {e}"),
        );
        for owed in [0, 10_000, -1] {
            let removed = R::CloseLegRemoved { owed, oid: "917000133".into() };
            let old = format!(
                "fxcm: the venue removed the close of {owed} units (order 917000133) without filling it: nothing \
                 of it closed"
            );
            renders(&removed, &old);
            let earlier = R::CloseTimeRanOut { trade_id: "102".into(), more: 0 };
            renders(
                &R::CloseAndThen {
                    earlier: Box::new(earlier.clone()),
                    then: Box::new(removed.clone()),
                },
                &format!("{earlier}; {old}"),
            );
            // The bind's own refusal, which the words carried as text before it was typed.
            let bind = || Box::new(R::KeptName { why: w() });
            renders(
                &R::MissedCannotRest { missed: Box::new(removed.clone()), why: bind() },
                &format!(
                    "{old}; and the limit could not rest as the trade's take-profit: fxcm: {words}"
                ),
            );
            renders(
                &R::MissedCannotRestMayRest { missed: Box::new(removed), why: bind() },
                &format!(
                    "{old}; and the limit could not rest as the trade's take-profit: fxcm: {words} (an order sent for \
                     the take-profit has no answer: it MAY rest at the venue, and reconcile reports it)"
                ),
            );
        }
    }
}

/// **A cancel of an exit bound to several trades that left legs renders back to the words
/// `crate::execution::exit::group::ExitGroup::cancel` built** (`fxcm: N of the M exits of this order <state>`, the failed
/// legs after `: `, the time bound's clause after `; `).
#[test]
fn every_exit_cancel_that_left_legs_renders_back_to_its_words() {
    use RefusalFxcmOrder as R;
    let (left, of) = (2, 3);
    let head = |state: &str| format!("fxcm: {left} of the {of} exits of this order {state}");
    const LATE: &str = "; the time bound of one command ran out before the rest were tried";
    for legs in WORDS {
        let l = || legs.to_string();
        renders(
            &R::ExitsResting { left, of, legs: l() },
            &format!("{}: {legs}", head("are still resting")),
        );
        renders(
            &R::ExitsMayRest { left, of, legs: l() },
            &format!("{}: {legs}", head("may still rest")),
        );
        renders(
            &R::ExitsGone { left, of, legs: l() },
            &format!("{}: {legs}", head("are no longer held by the venue")),
        );
        renders(
            &R::ExitsSomeUntried { left, of, legs: l() },
            &format!("{}: {legs}{LATE}", head("are still resting")),
        );
    }
    renders(&R::ExitsUntried { left, of }, &format!("{}{LATE}", head("are still resting")));
}

/// A failure of the shim is the refusal it is, in its `Display`'s words: one text, two doors.
#[test]
fn a_shim_failure_refuses_in_its_display_words() {
    let classes = [
        LoginFailureClass::Reported,
        LoginFailureClass::Disconnected,
        LoginFailureClass::NoResponse,
        LoginFailureClass::SdkInitFailed,
        LoginFailureClass::TradingSessionRequired,
        LoginFailureClass::ShimPredatesErrorReporting,
    ];
    let mut failures = vec![FxcmError::Unavailable];
    for words in WORDS {
        failures
            .extend(classes.map(|class| FxcmError::LoginFailed { class, message: words.into() }));
        failures.push(FxcmError::CredentialsRefused { message: words.into() });
        for code in [0, -6, -100, i32::MIN, i32::MAX] {
            failures.push(FxcmError::Native { code, message: words.into() });
            failures.push(FxcmError::SentUnknown { code, message: words.into(), lookup: None });
        }
    }
    for failure in failures {
        renders(&failure.refused(), &failure.to_string());
    }
}

/// An archive file's refusal shows the FILE's id, once: `fxcm.history.file` only forwards it under the url.
#[test]
fn an_archive_file_refusal_shows_the_files_id() {
    let why = RefusalFxcmArchiveFile::Status { status: 404 };
    let file = RefusalFxcmHistory::File { url: "u".into(), why };
    assert_eq!(file.id(), RefusalFxcmHistoryId::File);
    assert_eq!(file.shown_id(), "fxcm.history.file.status");
    assert_eq!(file.carried().declared_id(), Some("fxcm.history.file.status"));
    assert_eq!(file.carried().text(), "fxcm candle archive u: HTTP 404");
}

/// A cross through the hub and a refusal with what FXCM said of its subscriptions show the id they box, once, at any
/// depth: each only forwards the inner refusal with its leg or its words.
#[test]
fn a_hub_leg_and_a_subscription_refusal_show_the_id_they_box() {
    let leg = RefusalFxcmSymbol::NoPair { from: "JPY".into(), to: "USD".into() };
    let hub = RefusalFxcmSymbol::ThroughHub {
        quote: "JPY".into(),
        account: "EUR".into(),
        from: "JPY".into(),
        to: "USD".into(),
        why: Box::new(leg),
    };
    assert_eq!(hub.id(), RefusalFxcmSymbolId::ThroughHub);
    assert_eq!(hub.shown_id(), "fxcm.symbol.no_pair");
    let said = RefusalFxcmSymbol::WithSubscriptionRefusals { why: Box::new(hub), said: "x".into() };
    assert_eq!(said.id(), RefusalFxcmSymbolId::WithSubscriptionRefusals);
    assert_eq!(said.shown_id(), "fxcm.symbol.no_pair");
    assert_eq!(said.carried().declared_id(), Some("fxcm.symbol.no_pair"));
    assert_eq!(said.carried().text(), said.to_string());
}

/// Floats a size or a rate hole may carry: whole, fractional, negative, zero, and not finite (written as Rust's text).
const FLOATS: [f64; 6] = [1500.0, 1.0925, -1.0, 0.0, f64::NAN, f64::INFINITY];

/// **The placement and modify seam renders back to the words its `format!` wrote before it was typed**
/// (`crate::execution::event_mapper`'s `lots_for`, `kind_refusal`, `preflight_request`, `plan_modify` and
/// `resolve_unknown_modify`, the submit in `crate::execution`, `crate::instrument::names::names_among`).
#[test]
fn every_placement_and_modify_refusal_renders_back_to_its_words() {
    use RefusalFxcmOrder as R;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
    let e = FxcmError::Native { code: -6, message: "ORA-20115".into() };
    let native = || Box::new(e.refused());
    for words in WORDS {
        let w = || words.to_string();
        renders(&R::KeptName { why: w() }, &format!("fxcm: {words}"));
        renders(
            &R::BaseUnitUnread { instrument: w(), error: native() },
            &format!(
                "fxcm could not read the base unit size for {words} ({e}), so `qty` cannot be converted to a lot \
                 count. Refusing rather than assuming a multiplier"
            ),
        );
        renders(
            &R::KindUnrecognized { word: w() },
            &format!(
                "fxcm cannot place an unrecognised order type `{words}` — it would rest as a plain limit entry, \
                 which is not what that kind means; order refused"
            ),
        );
        renders(
            &R::KindNotPlaced { order_type: w() },
            &format!(
                "fxcm places only `market`, `limit` and (as a trade's protective order) `stop` orders; `{words}` is \
                 not one of them and would otherwise rest as a plain limit entry, which is not what that kind means"
            ),
        );
        renders(&R::NoSuchKind { order_type: w() }, &format!("fxcm places no `{words}` order"));
        renders(
            &R::ModifyNotConfirmed { requested: 1.1025, why: w(), rate: 1.103 },
            &format!(
                "fxcm modify to 1.1025 got no confirmed answer ({words}); NOT confirmed: the venue still shows 1.103 \
                 but the edit may still apply, reconcile decides"
            ),
        );
        renders(
            &R::ModifyUnreadable { requested: 1.1025, why: w() },
            &format!(
                "fxcm modify to 1.1025 got no confirmed answer ({words}) and this shim cannot read the order back: \
                 its rate is UNKNOWN until reconcile reports it"
            ),
        );
        renders(
            &R::ModifyReadBackFailed { requested: 1.1025, why: w(), error: w() },
            &format!(
                "fxcm modify to 1.1025 got no confirmed answer ({words}) and the order could not be read back \
                 ({words}): its rate is UNKNOWN until reconcile reports it"
            ),
        );
        let note = RefusalFxcmSubscribe::Refused { instrument: w(), said: w() };
        renders(&R::Subscribe { why: note.clone() }, &note.to_string());
        renders(
            &R::WithSubscriptionNote { why: native(), note: note.clone() },
            &format!("{e}; {note}"),
        );
        renders(
            &R::WithSubscriptionNoteNotSent { why: native(), note: note.clone() },
            &format!("{e}; {note}"),
        );
    }
    for x in FLOATS {
        renders(
            &R::BaseUnitNotPositive { base_unit_size: x },
            &format!(
                "fxcm cannot size an order: the venue reported a base unit size of {x} for this instrument, which \
                 is not a positive finite number. Nothing can be converted from it, and guessing a multiplier is \
                 how a size nobody chose gets placed"
            ),
        );
        renders(
            &R::QtyNotPositive { qty: x },
            &format!("fxcm: qty {x} is not a positive, finite size in base units"),
        );
        renders(
            &R::LimitPriceNotARate { px: x },
            &format!("fxcm: limit price {x} is not a positive, finite rate; order refused"),
        );
        renders(
            &R::ModifyPriceNotARate { px: x },
            &format!("fxcm: modify price {x} is not a positive, finite rate"),
        );
        renders(
            &R::ModifySize { new_qty: x, order_qty: 1000.0 },
            &format!(
                "fxcm modifies the price of a resting order only: a new size ({x}, was 1000) is not supported. \
                 Cancel it and place a new order at the new size"
            ),
        );
    }
    renders(
        &R::NotWholeLots { base_unit_size: 1000.0, qty: 1500.0, below: 1000.0, above: 2000.0 },
        "fxcm places whole LOTS of 1000 base units: qty 1500 is not a multiple of that, and this venue has no way \
         to place a fraction of a lot (the shim sets `Amount = base_unit * lots` with an integer lot count). The \
         nearest placeable sizes are 1000 and 2000. Rounding to one of them is what this adapter used to do \
         silently, which is why it refuses instead",
    );
    renders(
        &R::TooManyLots { qty: 3e12, lots: 3e9, base_unit_size: 1000.0 },
        "fxcm: qty 3000000000000 is 3000000000 lots of 1000 base units, which exceeds the shim's i32 `lots` \
         parameter",
    );
    renders(
        &R::ModifyNoPrice,
        "fxcm modifies the price of a resting order only, and this modify names none",
    );
    for shared in [
        RefusalBridgeCoreOrder::AlreadyGone,
        RefusalBridgeCoreOrder::TooOldToModify { waited_s: 6.5, max_s: 5 },
    ] {
        renders(&R::Shared { why: shared.clone() }, &shared.to_string());
    }
}

/// **A reduce-only order's route and a close by trade id render back to their words** (`crate::execution::close`'s
/// `route`, `CloseHolds`, `plan_close` and `close_by_trade`; the shim's gaps, `crate::transport::sys::gaps`).
#[test]
fn every_route_and_close_refusal_renders_back_to_its_words() {
    use RefusalFxcmOrder as R;
    let e = FxcmError::Native { code: -8, message: "timeout".into() };
    let native = || Box::new(e.refused());
    renders(
        &R::StopOnNetting,
        "fxcm places a stop only as an order bound to a trade, and a netting account has no per-trade orders: a \
         stop is not available on this account",
    );
    for mode in
        ["a netting account", "a hedging account", "an account whose mode this shim cannot read"]
    {
        renders(
            &R::StopNotReduceOnly { mode },
            &format!(
                "fxcm refuses a stop that is not reduce-only on {mode}: it would rest as an entry order, which OPENS \
                 a new trade when it is hit. Its stop is the protective order of a trade: send it reduce-only"
            ),
        );
        renders(
            &R::LimitUnpriced { mode },
            &format!(
                "fxcm refuses a reduce-only LIMIT order with no price on {mode}: unpriced, it would rest as an entry \
                 order at a fixed distance from the quote, which OPENS a new trade when it is hit. Name the price it \
                 rests at, or close with a reduce-only market order"
            ),
        );
    }
    renders(&R::NoClosingOrderSent, "fxcm: no closing order was sent");
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &R::CloseHeld { instrument: w(), age_s: 1, left_s: 59, hold_s: 60 },
            &format!(
                "fxcm: a close of {words} was sent 1 s ago and the venue gave no usable answer, so it MAY have \
                 happened (only its request id came back, so its fill cannot be routed and the node may still show \
                 the position). A further reduce-only close of {words} is refused for 59 more s (the hold is 60 s) \
                 rather than risk closing a second trade; the venue's open trades are the truth (`trade reconcile ls` \
                 shows the difference), and a close sent after the hold is planned against them"
            ),
        );
        renders(
            &R::CloseGap { shim: w(), missing: w() },
            &format!(
                "the shim this process opened — {words} — exports no `{words}`, so it cannot close a trade by its \
                 id. On a hedging account an opposite market order OPENS a second trade instead of closing the \
                 first, so this order is refused rather than sent. Reinstall the shim built from this release with \
                 `just fxcm-package <root> <shim>`; `docs/ops/fxcm-forexconnect.md` is the operator page"
            ),
        );
        renders(
            &R::CloseLimitGap { shim: w(), missing: w() },
            &format!(
                "the shim this process opened — {words} — exports no `{words}`, so it cannot close a trade by its \
                 id never worse than a price. The market already reaches this reduce-only LIMIT, so the trade's own \
                 take-profit would sit on the wrong side of it and the venue refuses that: this order is refused \
                 rather than sent. Reinstall the shim built from this release with `just fxcm-package <root> \
                 <shim>`; `docs/ops/fxcm-forexconnect.md` is the operator page"
            ),
        );
        renders(
            &R::ExitGap { shim: w(), missing: w() },
            &format!(
                "the shim this process opened — {words} — exports no `{words}`, so it cannot place a stop or a \
                 take-profit bound to a trade. On a hedging account the only order it could send instead is an \
                 ENTRY order, which OPENS a new trade when it is hit, so this order is refused rather than sent. \
                 Reinstall the shim built from this release with `just fxcm-package <root> <shim>`; \
                 `docs/ops/fxcm-forexconnect.md` is the operator page"
            ),
        );
        renders(
            &R::OpenTradesUnread { error: native() },
            &format!("fxcm could not read the account's open trades, so nothing was sent: {e}"),
        );
        renders(&R::OpenTradesUnparsed { why: w() }, &format!("fxcm: {words}"));
        renders(
            &R::OpenExitsUnread { error: native() },
            &format!("fxcm could not read the account's resting exits, so nothing was sent: {e}"),
        );
        renders(&R::OpenExitsUnparsed { why: w() }, &format!("fxcm: {words}"));
        for (held, order, units) in
            [("long", "sell", 1000), ("short", "buy", 0), ("long", "sell", -5)]
        {
            renders(
                &R::NoTradeToClose { held, instrument: w(), order, units },
                &format!(
                    "fxcm: no open {held} trade on {words} for a reduce-only {order} of {units} to close; a \
                     reduce-only order never opens one"
                ),
            );
        }
        let rejected = R::RejectedAfterAccepting { words: w() };
        renders(
            &R::CloseLegRejected { owed: 10_000, oid: w(), why: Box::new(rejected.clone()) },
            &format!(
                "fxcm: the venue removed the close of 10000 units (order {words}) without filling it ({rejected}): \
                 nothing of it closed"
            ),
        );
    }
}

/// **An exit's shape and its bind to trades render back to their words** (`crate::execution::exit`'s `exit_shape`,
/// `plan_exits`, `place_plan` and `abandon`; `crate::execution::exit_session`'s `bind_exit` and `rest_refused`).
#[test]
fn every_exit_bind_refusal_renders_back_to_its_words() {
    use RefusalFxcmOrder as R;
    let e = FxcmError::Native {
        code: -6,
        message: "ORA-20114: more than one order of this type".into(),
    };
    let native = || Box::new(e.refused());
    renders(
        &R::StopWithLimitPrice,
        "fxcm refuses a stop that also names a limit `price` (a stop-LIMIT): its stop is a market stop that closes \
         its trade at the venue's price",
    );
    renders(
        &R::StopTriggerSource,
        "fxcm triggers a stop on its own quote (the bid for a sell, the ask for a buy): a mark or index trigger \
         cannot be chosen, and the venue's own is not substituted for it",
    );
    renders(&R::ExitBoundNoTrade, "fxcm: the exit bound no trade");
    for what in ["trigger price", "limit price"] {
        for x in FLOATS {
            renders(
                &R::ExitRateNotARate { what, p: x },
                &format!("fxcm: the {what} {x} is not a positive, finite rate; order refused"),
            );
        }
        renders(
            &R::ExitRateMissing { what },
            &format!("fxcm: the {what} is missing; order refused"),
        );
    }
    renders(
        &R::CloseLimitRefusedCannotRest {
            rate: 1.0945,
            missed: native(),
            why: Box::new(R::ExitBoundNoTrade),
        },
        &format!(
            "fxcm: the close never worse than 1.0945 was refused ({e}), and the limit could not rest as the trade's \
             take-profit either: fxcm: the exit bound no trade"
        ),
    );
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &R::ExitKindNotBound { order_type: w() },
            &format!("fxcm binds only a `stop` and a `limit` to a trade; `{words}` is neither"),
        );
        for word in ["stop", "take-profit limit"] {
            renders(
                &R::NoTradeToBind {
                    held: "long",
                    instrument: w(),
                    order: "sell",
                    word,
                    units: 1000,
                },
                &format!(
                    "fxcm: no open long trade on {words} for a reduce-only sell {word} of 1000 to bind to; a \
                     reduce-only order never opens one, and this venue's {word} is bound to a trade"
                ),
            );
            renders(
                &R::EveryTradeBound { held: "short", instrument: w(), word, blocking: w() },
                &format!(
                    "fxcm: every open short trade on {words} already has a {word} bound to it ({words}); the venue \
                     allows one stop and one take-profit per trade: modify or cancel that one instead of placing \
                     another. (An exit this node did not place, as after a restart, is taken over by a {word} of its \
                     own rate and trade size)"
                ),
            );
            renders(
                &R::NoWholeTrades { word, held: "long", instrument: w(), units: 2500, sizes: w() },
                &format!(
                    "fxcm: a {word} binds to WHOLE trades and neither one of the free long trades on {words} nor the \
                     oldest of them added up holds exactly 2500 units (free, oldest first: {words}). The venue \
                     refuses an exit for a part of a trade (ORA-20134), so ask for the size of one trade, or of the \
                     oldest trades added up"
                ),
            );
            renders(
                &R::ExitTimeRanOut { word, trade_id: w(), done: 1, of: 3 },
                &format!(
                    "fxcm: the time bound of one order ran out before the {word} on trade {words} (1 of 3 trades \
                     were done), so the order is refused whole"
                ),
            );
            let note = format!(
                "the {word} sent for trade {words} got no usable answer and MAY rest at the venue, so the order's \
                 outcome is UNKNOWN"
            );
            renders(
                &R::ExitLegUnknown { word, trades: 3, trade_id: w() },
                &format!("fxcm: the {word} covers 3 trades and {note}"),
            );
            let note = format!(
                "the {word} for trade {words} was refused: {e}, so the order is refused whole"
            );
            renders(
                &R::ExitLegRefused { word, trades: 3, trade_id: w(), error: native() },
                &format!("fxcm: the {word} covers 3 trades and {note}"),
            );
        }
        renders(
            &R::ExitAmountNotAFigure { units: i64::MAX, trade_id: w() },
            &format!(
                "fxcm: the amount {} of trade {words} is not a figure the shim takes",
                i64::MAX
            ),
        );
        renders(&R::Abandoned { why: native(), tail: w() }, &format!("{e}{words}"));
    }
}

/// **A modify of an exit bound to several trades renders back to its words** (`crate::execution::exit::group`'s
/// `Want::of`, `ExitGroup::modify`, its reprice, grow and shrink).
#[test]
fn every_exit_modify_refusal_renders_back_to_its_words() {
    use RefusalFxcmOrder as R;
    let e = FxcmError::Native { code: -6, message: "ORA-20115: refused".into() };
    let native = || Box::new(e.refused());
    renders(
        &R::ExitModifyNamesNeither,
        "fxcm modifies the price or the size of a resting exit, and this modify names neither",
    );
    renders(&R::ShrinkTimeRanOut, "the time bound of one command ran out");
    for x in FLOATS {
        renders(
            &R::ExitSizeNotWhole { new_qty: x },
            &format!(
                "fxcm: the new size {x} is not a positive whole number of base units; modify refused"
            ),
        );
    }
    for word in ["stop", "take-profit limit"] {
        renders(
            &R::ExitSizeLeavesNothing { total: 1000, word, filled: 2000 },
            &format!(
                "fxcm: the new size 1000 leaves nothing for the {word} to cover (2000 already fired); cancel the \
                 order instead"
            ),
        );
        renders(
            &R::ExitTooFewFree { got: 1000, word, need: 2000 },
            &format!(
                "fxcm: only 1000 more units of open trades are free for the {word} (asked for 2000 more): a {word} \
                 never covers more than the position holds"
            ),
        );
        renders(
            &R::ExitGrowMayRest { why: native(), word },
            &format!("{e} (a {word} it sent MAY rest at the venue: reconcile will list it)"),
        );
    }
    for words in WORDS {
        let w = || words.to_string();
        renders(
            &R::ExitTakenOverModify { word: "stop", instrument: w() },
            &format!(
                "fxcm: this stop was taken over after a gatewayhub restart, and other stops of its rate rest on \
                 {words} that no order of this node names: it may be one leg of several whose others cannot be \
                 found, and a modify would move this one alone. Cancel it and place the stop again"
            ),
        );
        let ran_out = R::RepriceTimeRanOut { word: "stop", trade_id: w() };
        renders(
            &ran_out,
            &format!(
                "the time bound of one command ran out before the stop on trade {words} was moved"
            ),
        );
        let not_moved = R::RepriceLegRefused { word: "stop", trade_id: w(), error: native() };
        renders(&not_moved, &format!("the stop on trade {words} was not moved: {e}"));
        for why in [ran_out, not_moved] {
            renders(
                &R::RepricePutBack { why: Box::new(why.clone()) },
                &format!("fxcm: {why}; the exits that had moved were put back, so no rate changed"),
            );
            renders(
                &R::RepriceStuck { why: Box::new(why.clone()), stuck: w() },
                &format!(
                    "fxcm: {why}; these could NOT be put back, so the exits rest at different rates until the next \
                     modify: {words}"
                ),
            );
        }
        renders(
            &R::ExitNotWholeTotals { word: "stop", trades: w(), totals: w() },
            &format!(
                "fxcm: the stop covers whole trades ({words}), so a smaller size must be one of these totals: \
                 {words}; the venue refuses an exit for a part of a trade (ORA-20134)"
            ),
        );
        let gone = R::ShrinkLegGone { order_id: w(), trade_id: w() };
        renders(
            &gone,
            &format!(
                "order {words} on trade {words} is no longer held by the venue (it fired or was removed; its own \
                 event follows)"
            ),
        );
        let stuck = R::ShrinkLegNotRemoved { order_id: w(), trade_id: w(), error: native() };
        renders(&stuck, &format!("order {words} on trade {words} was not removed: {e}"));
        for why in [gone, stuck, R::ShrinkTimeRanOut] {
            renders(
                &R::ShrinkStopped { total: 2000, why: Box::new(why.clone()) },
                &format!("fxcm: the size was lowered only as far as 2000: {why}"),
            );
        }
    }
}

/// **Every order event this bridge refuses with declares the outcome its catalog id said** (4c step 1: beside an `error`
/// the id is no longer written, so the error alone says whether the order may be live): one row per producer and the id
/// it passes (`vike_bridge_core::error_table::assert_outcomes_kept`). Not a row: `crate::execution::close`'s
/// `CloseHolds::refusal` (`CloseHeld`, routed as `order.venue_capability` and declared `NotNow`: a hold that passes, kept
/// as declared), the shared doors' OUTCOME UNKNOWN answers (`cancel_rejected`, `modify_rejected`) and the node's own
/// ends (`close::node_cancel`), which wrote no id.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalFxcmOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Core;
    use vike_model::RefusalOrderId as Was;
    use vike_model::RefusalOrderId::{
        ModifyRefused, NotSent, OutcomeUnknown, VenueCapability, VenueRefused,
    };
    let mut rows: Vec<(&str, vike_utility::errors::FailureOutcome, Was)> = [
        // ---- a submit (`crate::execution`'s `run`, through `event_mapper::map_placement`) ----
        (Id::KindUnrecognized, VenueCapability), // `event_mapper::kind_refusal`
        (Id::KindNotPlaced, VenueCapability),    // `event_mapper::kind_refusal`
        (Id::Shared, NotSent),                   // `too_old_to_send`, `late_close_size`
        (Id::KeptName, NotSent),                 // `instrument::names::wire_name`
        (Id::Subscribe, NotSent),                // a definite subscription refusal
        (Id::BaseUnitUnread, NotSent),           // `FxcmSession::base_unit_size`
        (Id::BaseUnitNotPositive, NotSent),      // `event_mapper::lots_for`
        (Id::QtyNotPositive, NotSent),           // `event_mapper::lots_for`
        (Id::NotWholeLots, NotSent),             // `event_mapper::lots_for`
        (Id::TooManyLots, NotSent),              // `event_mapper::lots_for`
        (Id::KindUnrecognized, NotSent),         // `event_mapper::preflight_request`
        (Id::KindNotPlaced, NotSent),            // `event_mapper::preflight_request`
        (Id::LimitPriceNotARate, NotSent),       // `event_mapper::preflight_request`
        (Id::StopOnNetting, VenueCapability),    // `close::route`'s `Route::Refuse`
        (Id::StopNotReduceOnly, VenueCapability), // `close::route`
        (Id::LimitUnpriced, VenueCapability),    // `close::route`
        (Id::CloseGap, VenueCapability),         // `close::route`, `FxcmSession::close_gap`
        (Id::ExitGap, VenueCapability),          // `close::route`, `FxcmSession::exit_gap`
        (Id::CloseLimitGap, VenueCapability), // `CloseDesk::limit_now`, `FxcmSession::close_limit_gap`
        (Id::NoSuchKind, VenueCapability),    // `CloseDesk::route_order`
        (Id::ExitRateNotARate, VenueCapability), // `exit::exit_shape`
        (Id::ExitRateMissing, VenueCapability), // `exit::exit_shape`
        (Id::StopWithLimitPrice, VenueCapability), // `exit::exit_shape`
        (Id::StopTriggerSource, VenueCapability), // `exit::exit_shape`
        (Id::ExitKindNotBound, VenueCapability), // `exit::exit_shape`
        // `commands::leg_failure` of a close (`close::close_by_trade`) or an exit's bind (`exit::bind_exits`,
        // `exit_session::bind_exit`, `exit_session::rest_refused`): a read before the send is NOT SENT
        (Id::OpenTradesUnread, NotSent), // `close::close_by_trade`, `exit::read_book`
        (Id::OpenExitsUnread, NotSent),  // `exit::read_book`
        (Id::OpenTradesUnparsed, VenueRefused), // `close::close_by_trade`, `exit::read_book`
        (Id::OpenExitsUnparsed, VenueRefused), // `exit::read_book`
        (Id::NoTradeToClose, VenueRefused), // `close::plan_close`
        (Id::CloseAmountNotAFigure, VenueRefused), // `close::close_by_trade`
        (Id::NoClosingOrderSent, VenueRefused), // `close::close_by_trade`
        (Id::NoTradeToBind, VenueRefused), // `exit::plan_exits`
        (Id::EveryTradeBound, VenueRefused), // `exit::plan_exits`
        (Id::NoWholeTrades, VenueRefused), // `exit::plan_exits`
        (Id::ExitAmountNotAFigure, VenueRefused), // `exit::place_plan`
        (Id::ExitTimeRanOut, VenueRefused), // `exit::place_plan`
        (Id::ExitLegRefused, VenueRefused), // `exit::place_plan`
        (Id::Abandoned, VenueRefused),   // `exit::abandon`
        (Id::ExitBoundNoTrade, VenueRefused), // `exit_session::bind_exit`
        (Id::CloseLimitRefusedCannotRest, VenueRefused), // `exit_session::rest_refused`
        (Id::WithSubscriptionNote, VenueRefused), // `commands::with_subscription_note`
        (Id::WithSubscriptionNoteNotSent, NotSent), // `commands::with_subscription_note`
        (Id::WithSubscriptionNoteNotSent, VenueCapability), // `commands::with_subscription_note`
        // ---- a dead session (`session::refuse_every_command`, `session::open_session`) ----
        (Id::SessionUnavailable, NotSent), // `refuse_command`'s submit (`VenueRestRefusing`)
        (Id::SessionUnavailable, VenueCapability), // `refuse_command`'s modify
        (Id::SessionOpenedLate, NotSent),  // `refuse_command`'s submit
        (Id::SessionOpenedLate, VenueCapability), // `refuse_command`'s modify
        (Id::SessionUnavailableCancel, NotSent), // `session::refuse`'s cancel (`VenueRestRefusing::not_sent`)
        (Id::SessionOpenedLateCancel, NotSent),  // `session::refuse`'s cancel
        // ---- a cancel (`commands::cancel_resting`, `exit_session::cancel_exit`) ----
        (Id::NoRestingOrder, NotSent), // `commands::nothing_to_act_on`
        (Id::Unbuilt, NotSent),        // `commands::nothing_to_act_on`
        (Id::ExitsUntried, NotSent),   // `exit_session::cancel_exit` (`commands::definite_failure`)
        (Id::ExitsSomeUntried, VenueRefused), // `exit_session::cancel_exit`
        (Id::ExitsResting, VenueRefused), // `exit_session::cancel_exit`
        // ---- a modify (`crate::execution`'s `run`, through `event_mapper::map_modify`; `exit_session::modify_exit`) ----
        (Id::ModifySize, VenueCapability), // `event_mapper::plan_modify`
        (Id::ModifyPriceNotARate, NotSent), // `event_mapper::plan_modify`, `exit::group::Want::of`
        (Id::ModifyNoPrice, NotSent),      // `event_mapper::plan_modify`
        (Id::NoRestingOrder, NotSent),     // `commands::nothing_to_act_on`
        (Id::Unbuilt, NotSent),            // `commands::nothing_to_act_on`
        (Id::KeptName, NotSent),           // `instrument::names::wire_name`
        (Id::ModifyNotConfirmed, OutcomeUnknown), // `commands::edit_resting`'s `settle_lost_modify`
        (Id::ModifyUnreadable, OutcomeUnknown), // `commands::edit_resting`'s `settle_lost_modify`
        (Id::ModifyReadBackFailed, OutcomeUnknown), // `commands::edit_resting`'s `settle_lost_modify`
        (Id::ExitSizeNotWhole, NotSent),            // `exit::group::Want::of`
        (Id::ExitModifyNamesNeither, NotSent),      // `exit::group::Want::of`
        // `exit::group::Modified::events` (`commands::definite_failure` over `order.amend_refused`)
        (Id::ExitTakenOverModify, ModifyRefused), // `ExitGroup::modify`
        (Id::RepricePutBack, ModifyRefused),      // `ExitGroup::reprice`
        (Id::RepriceStuck, ModifyRefused),        // `ExitGroup::reprice`
        (Id::ExitSizeLeavesNothing, ModifyRefused), // `ExitGroup::resize`
        (Id::OpenTradesUnread, NotSent),          // `ExitGroup::resize`'s `exit::read_book`
        (Id::OpenExitsUnread, NotSent),           // `ExitGroup::resize`'s `exit::read_book`
        (Id::OpenTradesUnparsed, ModifyRefused),  // `ExitGroup::resize`'s `exit::read_book`
        (Id::OpenExitsUnparsed, ModifyRefused),   // `ExitGroup::resize`'s `exit::read_book`
        (Id::NoTradeToBind, ModifyRefused),       // `ExitGroup::resize`'s `exit::plan_exits`
        (Id::EveryTradeBound, ModifyRefused),     // `ExitGroup::resize`'s `exit::plan_exits`
        (Id::NoWholeTrades, ModifyRefused),       // `ExitGroup::resize`'s `exit::plan_exits`
        (Id::ExitTooFewFree, ModifyRefused),      // `ExitGroup::resize`
        (Id::ExitAmountNotAFigure, ModifyRefused), // `ExitGroup::resize`'s `exit::place_plan`
        (Id::ExitTimeRanOut, ModifyRefused),      // `ExitGroup::resize`'s `exit::place_plan`
        (Id::ExitLegRefused, ModifyRefused),      // `ExitGroup::resize`'s `exit::place_plan`
        (Id::Abandoned, ModifyRefused),           // `ExitGroup::resize`'s `exit::place_plan`
        (Id::ExitNotWholeTotals, ModifyRefused),  // `ExitGroup::shrink`
        (Id::ShrinkStopped, ModifyRefused),       // `ExitGroup::shrink`
        // ---- the event lane (`event_mapper::map_fxcm_event`'s `rejected` envelope, an `OrderCanceled`) ----
        (Id::RejectedAfterAccepting, VenueRefused),
    ]
    .into_iter()
    .map(|(id, was)| (id.word(), id.failure_outcome(), was))
    .collect();
    rows.extend([
        (Core::AlreadyGone.word(), Core::AlreadyGone.failure_outcome(), VenueRefused), // `commands::already_gone`
        (Core::TooOldToModify.word(), Core::TooOldToModify.failure_outcome(), NotSent), // `commands::answer_stale_modify`
    ]);
    // A failed session call (`FxcmSession`'s): `FxcmError::refused` beside `FxcmError::refusal`, the pair a placement
    // (`Route::Place`), a cancel (`commands::cancel_resting`), a modify (`commands::edit_resting`) and a close's or an
    // exit's first leg (`commands::leg_failure`, `commands::definite_failure`) carry.
    let mut failures = vec![FxcmError::Unavailable];
    for class in [LoginFailureClass::Reported, LoginFailureClass::NoResponse] {
        failures.push(FxcmError::LoginFailed { class, message: "m".into() });
    }
    failures.push(FxcmError::CredentialsRefused { message: "m".into() });
    for code in [0, -3, -6, -8, -10, -11, -12, -15, -16] {
        failures.push(FxcmError::Native { code, message: "ORA-20115: refused".into() });
        failures.push(FxcmError::SentUnknown { code, message: "m".into(), lookup: None });
    }
    for failure in &failures {
        let why = failure.refused();
        rows.push((why.id().word(), why.id().failure_outcome(), failure.refusal()));
    }
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}

/// **Every link note renders back to the words `crate::account::venue_link` wrote before it was typed** (decision
/// 0319; the observe spec's §3 row L): at the edges its hole takes (`WORDS`), its checked code is its code, and its
/// `Display` and a screen's words (`vike_execution::testing::said`, through the generated table) are the old ones,
/// kept here (`the ForexConnect session is {name}` over each status's name, and the effect literals); every id is built.
#[test]
fn every_link_note_renders_back_to_its_words() {
    use NoteFxcmLink as N;
    let mut built = std::collections::BTreeSet::new();
    let mut renders = |note: N, old: &str| {
        assert_eq!(note.checked_error(), Some(note.error_code()), "{note:?}");
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old ones");
        let screen = vike_execution::testing::said(Some(&note.error_code()), "<not in the table>");
        assert_eq!(screen, old, "{note:?}: a screen's words");
        built.insert(note.id().word());
    };
    let session = |name: &str| format!("the ForexConnect session is {name}");
    renders(N::SessionDisconnected, &session("Disconnected"));
    renders(N::SessionConnecting, &session("Connecting"));
    renders(
        N::SessionTradingRequested,
        &session("asking for a trading session this bridge never selects"),
    );
    renders(N::SessionReconnecting, &session("Reconnecting (the SDK reconnects by itself)"));
    renders(N::SessionDisconnecting, &session("Disconnecting"));
    renders(N::SessionLost, &session("SessionLost"));
    renders(N::SessionPriceReconnecting, &session("reconnecting its PRICE session"));
    renders(
        N::SessionPasswordChange,
        &session("connected, but FXCM requires the login's password to be changed"),
    );
    for words in WORDS {
        renders(N::LoginSaid { words: words.to_string() }, words);
    }
    let lost = "every order is refused: the ForexConnect SDK reconnects no more, and the gatewayhub rebuilds \
                the session (it logs in again, at the FX open while the market is closed)";
    renders(N::Lost, lost);
    let stale = "the trading session may still take orders, but prices read off the session may be stale until FXCM's \
                 price session is back";
    renders(N::PricesStale, stale);
    renders(N::PasswordRefusals, "orders may be refused until the password is changed");
    let refused = "every order is refused and nothing logs in again: change the key, then set the account's \
                   `account.active` off and on";
    renders(N::LoginRefused, refused);
    let retrying =
        "every order is refused while the bridge logs in again by itself, at growing pauses";
    renders(N::LoginRetrying, retrying);
    let every: std::collections::BTreeSet<_> =
        NoteFxcmLinkId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}
