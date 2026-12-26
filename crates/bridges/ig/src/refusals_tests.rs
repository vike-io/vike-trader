//! **Every [`RefusalIgOrder`] renders back to its words** (decision 0319): each variant, built at the edges its holes
//! take, has a `checked_error()` (the renderer writes its `Display` byte for byte), and its `Display` is the sentence
//! its site's `format!` wrote before, spelled out inline here. An outcome-unknown variant is compared with the shared
//! sentinel's words (`vike_bridge_core::refusals::RefusalBridgeCoreOrder`'s `CancelOutcomeUnknown` and
//! `ModifyOutcomeUnknown`) its site answered before.

use super::*;
use crate::execution::CLOSE_MARKET_ONLY;
use crate::execution::event_mapper::rejection_words;
use crate::transport::IG_HTTP;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_errors::ErrorEnum;
use vike_model::OrderType;

/// Words IG (or an id) may carry: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "IG says \"CS.D.EURUSD.MINI.IP\"", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const HELD: [f64; 7] = [-0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// HTTP statuses: the never-sent `0`, a refusal, the top.
const STATUSES: [u16; 3] = [0, 429, u16::MAX];

fn renders(why: &dyn ErrorEnum) {
    assert!(why.checked_error().is_some(), "does not render back to {:?}", why.to_string());
}

/// `why` renders back, and writes `old` byte for byte.
fn writes(why: &RefusalIgOrder, old: &str) {
    renders(why);
    assert_eq!(why.to_string(), old, "{why:?}");
}

fn cancel_unknown(words: String) -> String {
    RefusalBridgeCoreOrder::CancelOutcomeUnknown { words }.to_string()
}

fn modify_unknown(words: String) -> String {
    RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words }.to_string()
}

#[test]
fn every_words_variant_renders_back_to_its_words() {
    for words in WORDS {
        let w = || words.to_string();
        for (why, old) in [
            (
                RefusalIgOrder::UnvaluedMount { symbol: w() },
                format!(
                    "ig: what one unit of `{words}` is worth was not read when this account started (no kept row named \
                     it then), so an order on it would be booked at the wrong notional; once its row is kept \
                     (`vike-trader data instruments add --venue ig {words}`), restart the account and the start reads it"
                ),
            ),
            (
                RefusalIgOrder::SharesCommission { epic: w() },
                format!(
                    "ig: {words} is a SHARES market and IG charges commission on shares (share dealing and share CFDs) \
                     that this client reads from nowhere, so every fill would book commission 0 and the commission ledger \
                     would be wrong without a word; the order was refused rather than booked silently wrong. A \
                     position already held is closed as usual (a closing order reads no table)"
                ),
            ),
            (
                RefusalIgOrder::NoDealingCurrency { epic: w() },
                format!(
                    "ig: {words} lists no dealing currency in instrument.currencies[], so no currencyCode can be sent \
                     for it (IG restricts the field to that list); refused before anything reached IG"
                ),
            ),
            (
                RefusalIgOrder::NoWorkingOrder { order: w() },
                format!("no working order for {words}"),
            ),
            (
                RefusalIgOrder::CancelResultUnknown { reason: w() },
                format!(
                    "IG does not know whether the cancel took (reason {words}): the order's state is unconfirmed; the \
                     trade stream or IG's activity settles it"
                ),
            ),
            (
                RefusalIgOrder::CancelRejected { reason: w() },
                format!("IG rejected the cancel: {words}"),
            ),
            (
                RefusalIgOrder::CancelNotDeletion { deal_status: w(), status: w() },
                format!(
                    "IG's cancel confirm is not a deletion (dealStatus {words}, status {words}) — the order is NOT \
                     reported cancelled"
                ),
            ),
            (
                RefusalIgOrder::CancelUnconfirmedResultUnknown { reason: w() },
                cancel_unknown(format!(
                    "IG does not know whether the cancel took (reason {words}): the order's state is unconfirmed; the \
                     trade stream or IG's activity settles it"
                )),
            ),
            (
                RefusalIgOrder::ModifyRejected { reason: w() },
                format!("IG rejected the modify: {words}"),
            ),
            (
                RefusalIgOrder::ModifyNotAmendment { deal_status: w(), status: w() },
                format!(
                    "IG's modify confirm is not an amendment (dealStatus {words}, status {words})"
                ),
            ),
            (
                RefusalIgOrder::ModifyNoDealId { order: w() },
                format!(
                    "ig: no working order for {words} — this process holds no dealId for it (its confirm never \
                     answered, or it predates a restart)"
                ),
            ),
            (
                RefusalIgOrder::ModifyUnconfirmedResultUnknown { reason: w() },
                modify_unknown(format!(
                    "IG does not know whether the modify took (reason {words}): the order's level is unconfirmed \
                     until IG's working-order list is read for it"
                )),
            ),
            (RefusalIgOrder::MarketClosed { code: w() }, {
                let code = words;
                format!(
                    "{code} (the market takes no deal now: its snapshot.marketStatus is not TRADEABLE (CLOSED, \
                     EDITS_ONLY or OFFLINE); try again when IG reports TRADEABLE)"
                )
            }),
        ] {
            writes(&why, &old);
        }
        for status in STATUSES {
            let e = IG_HTTP.error(status, w());
            for (why, old) in [
                (RefusalIgOrder::http(&e), e.to_string()),
                (
                    RefusalIgOrder::TableUnread { epic: w(), status, words: w() },
                    format!(
                        "ig: could not read the dealing currencies of {words} ({e}), so no currencyCode can be \
                         chosen for it; the order was refused rather than guess one: retry"
                    ),
                ),
                (
                    RefusalIgOrder::CancelUnconfirmedNoConfirm {
                        deal_ref: w(),
                        status,
                        words: w(),
                    },
                    cancel_unknown(format!(
                        "cancel sent (dealReference {words}) but IG's /confirms did not answer ({e}) — the order's \
                         state is unconfirmed"
                    )),
                ),
                (
                    RefusalIgOrder::ModifyUnconfirmedNoConfirm {
                        deal_ref: w(),
                        status,
                        words: w(),
                    },
                    modify_unknown(format!(
                        "modify sent (dealReference {words}) but IG's /confirms did not answer ({e}) — the order's \
                         level is unconfirmed"
                    )),
                ),
            ] {
                writes(&why, &old);
            }
        }
    }
}

#[test]
fn every_fixed_variant_renders_back_to_its_words() {
    for (why, old) in [
        (
            RefusalIgOrder::ClosingOnly,
            "CLOSING_ONLY_TRADES_ACCEPTED_ON_THIS_MARKET (the market accepts closings only now (marketStatus not \
             TRADEABLE; the stream's DLG_FLAG says CLOSINGSONLY): an order that opens exposure is refused, one that \
             closes is not)"
                .to_string(),
        ),
        (
            RefusalIgOrder::BelowMinimumSize,
            "MINIMUM_ORDER_SIZE_ERROR (the size is below the market's dealingRules.minDealSize)".to_string(),
        ),
        (
            RefusalIgOrder::MarketOrdersNotAllowed,
            "MARKET_ORDERS_NOT_ALLOWED_ON_INSTRUMENT (dealingRules.marketOrderPreference does not allow a market \
             order on this market)"
                .to_string(),
        ),
        (
            RefusalIgOrder::CloseMarketOnly,
            "ig: a reduce_only close is MARKET-only (measured: IG's close endpoint cannot rest an order — its LIMIT \
             arm executes at level-or-better NOW and it has no STOP arm); submit it as order_type=market"
                .to_string(),
        ),
        (
            RefusalIgOrder::ModifyNotResting,
            "ig: only a resting LIMIT or STOP order can be modified".to_string(),
        ),
        (
            RefusalIgOrder::CancelUnconfirmedNoReference,
            cancel_unknown(
                "IG answered the cancel without a dealReference, so it could not be confirmed — the order may or \
                 may not still rest"
                    .to_string(),
            ),
        ),
        (
            RefusalIgOrder::ModifyUnconfirmedNoReference,
            modify_unknown(
                "IG answered the modify without a dealReference, so it could not be confirmed — the order's level \
                 is unconfirmed"
                    .to_string(),
            ),
        ),
    ] {
        writes(&why, &old);
    }
    assert_eq!(
        CLOSE_MARKET_ONLY,
        RefusalIgOrder::CloseMarketOnly.to_string(),
        "the const is the variant's words"
    );
}

/// A kind this bridge builds no order for is named as its `Display` writes it, an unrecognised word included.
#[test]
fn an_unbuilt_kind_renders_back_to_its_words() {
    let mut kinds: Vec<OrderType> =
        ["stop_limit", "take_profit", "market_if_touched"].map(OrderType::from_stored).to_vec();
    kinds.extend(WORDS.map(|w| OrderType::Unrecognized(w.to_string())));
    for kind in kinds {
        let old = format!(
            "ig builds no `{kind}` order (only market, limit and stop); refused, never sent as a market order"
        );
        writes(&RefusalIgOrder::UnbuiltKind { kind }, &old);
    }
}

/// The figures of a size change, and a missing level's `Debug` words, at every edge.
#[test]
fn a_modify_refusal_renders_its_figures_back() {
    for asked in HELD {
        for size in HELD {
            let old = format!(
                "ig: a working order's size cannot be modified (IG's PUT /workingorders/otc moves the level only; \
                 asked {asked}, order is {size}) — cancel and resubmit at the new size"
            );
            writes(&RefusalIgOrder::SizeNotModifiable { asked, size }, &old);
        }
    }
    let levels = std::iter::once(None).chain(HELD.map(Some));
    for new_price in levels {
        let old = format!("ig: the modify carries no usable new level ({new_price:?})");
        writes(&RefusalIgOrder::ModifyNoLevel { new_price: format!("{new_price:?}") }, &old);
    }
}

/// `rejection_words` keeps each explained code's words, and hands any other code back verbatim as IG's own (`Said`).
#[test]
fn a_rejection_code_keeps_its_words() {
    let closed = "the market takes no deal now: its snapshot.marketStatus is not TRADEABLE (CLOSED, EDITS_ONLY or \
                  OFFLINE); try again when IG reports TRADEABLE";
    let explained = [
        ("MARKET_CLOSED", closed),
        ("MARKET_CLOSED_WITH_EDITS", closed),
        ("MARKET_OFFLINE", closed),
        (
            "CLOSING_ONLY_TRADES_ACCEPTED_ON_THIS_MARKET",
            "the market accepts closings only now (marketStatus not TRADEABLE; the stream's DLG_FLAG says \
             CLOSINGSONLY): an order that opens exposure is refused, one that closes is not",
        ),
        ("MINIMUM_ORDER_SIZE_ERROR", "the size is below the market's dealingRules.minDealSize"),
        (
            "MARKET_ORDERS_NOT_ALLOWED_ON_INSTRUMENT",
            "dealingRules.marketOrderPreference does not allow a market order on this market",
        ),
    ];
    for (code, words) in explained {
        let why = rejection_words(code);
        renders(&*why);
        assert_eq!(why.to_string(), format!("{code} ({words})"));
    }
    for code in WORDS.into_iter().chain(["INSUFFICIENT_FUNDS", "REJECTED", "market_closed"]) {
        let why = rejection_words(code);
        renders(&*why);
        assert_eq!(why.to_string(), code, "any other code comes back as it was");
    }
}

/// **Each order refusal declares the outcome the catalog id its events carried said** (SPEC_NO_TEXT §5: beside an
/// `error` the id is no longer written, so the error alone says whether the order may be live): every pair
/// `crate::execution` writes, the order POST's failure for each kind of status.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalIgOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Shared;
    use vike_model::RefusalOrderId as Was;
    // `rejection_words` is `map_confirm`'s, `decode_trade_confirm`'s and `confirm_events`'
    let own = [
        (Id::MarketClosed, Was::VenueRefused),     // `rejection_words`
        (Id::ClosingOnly, Was::VenueRefused),      // `rejection_words`
        (Id::BelowMinimumSize, Was::VenueRefused), // `rejection_words`
        (Id::MarketOrdersNotAllowed, Was::VenueRefused), // `rejection_words`
        (Id::UnbuiltKind, Was::VenueCapability),   // `run`'s submit: `unbuilt_kind`
        (Id::UnvaluedMount, Was::NotSent),         // `run`'s submit: `unvalued_mount_refusal`
        (Id::CloseMarketOnly, Was::VenueCapability), // `run`'s submit: a `reduce_only` limit or stop
        (Id::TableUnread, Was::NotSent),             // `run`'s submit: `epic_wire`
        (Id::SharesCommission, Was::NotSent), // `run`'s submit: `epic_wire`'s `commission_refusal`
        (Id::NoDealingCurrency, Was::NotSent), // `run`'s submit: `epic_wire`'s `order_currency`
        (Id::NoWorkingOrder, Was::NotSent),   // `run`'s cancel: no `dealId` held
        (Id::CancelResultUnknown, Was::OutcomeUnknown), // `map_cancel_confirm`
        (Id::CancelRejected, Was::VenueRefused), // `map_cancel_confirm`
        (Id::CancelNotDeletion, Was::OutcomeUnknown), // `map_cancel_confirm`
        (Id::CancelUnconfirmedNoReference, Was::OutcomeUnknown), // `cancel_working_order`
        (Id::CancelUnconfirmedResultUnknown, Was::OutcomeUnknown), // `cancel_working_order`
        (Id::CancelUnconfirmedNoConfirm, Was::OutcomeUnknown), // `cancel_working_order`
        (Id::ModifyRejected, Was::VenueRefused), // `map_modify_confirm`
        (Id::ModifyNotAmendment, Was::OutcomeUnknown), // `map_modify_confirm`
        (Id::SizeNotModifiable, Was::VenueCapability), // `modify_working_order`
        (Id::ModifyNotResting, Was::ModifyRefused), // `modify_working_order`
        (Id::ModifyNoLevel, Was::NotSent),    // `modify_working_order`
        (Id::ModifyNoDealId, Was::NotSent),   // `modify_working_order`
        (Id::ModifyUnconfirmedNoReference, Was::OutcomeUnknown), // `modify_working_order`
        (Id::ModifyUnconfirmedResultUnknown, Was::OutcomeUnknown), // `modify_working_order`
        (Id::ModifyUnconfirmedNoConfirm, Was::OutcomeUnknown), // `modify_working_order`
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let shared = [
        (Shared::Said, Was::VenueRefused),      // `rejection_words`
        (Shared::TooOldToSend, Was::NotSent),   // `run`'s submit, both asks
        (Shared::TooOldToModify, Was::NotSent), // `run`'s modify
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let symbol = RefusalIgSymbolId::NoEpicNotSent; // `run`'s submit: `crate::epic::epic_of`
    let mut rows = [own.as_slice(), shared.as_slice()].concat();
    rows.push((symbol.word(), symbol.failure_outcome(), Was::NotSent));
    // `run`'s submit: the POST's failure as `RefusalIgOrder::http` names it, beside its error's id (never sent, IG's
    // refusal); one of unknown outcome asks `/confirms`, never refused.
    for status in [0, 400, 429] {
        let e = IG_HTTP.error(status, "m".to_string());
        let why = RefusalIgOrder::http(&e);
        rows.push((why.id().word(), why.id().failure_outcome(), e.to_venue_error().refusal()));
    }
    // Not here: `vike_execution`'s `RefusalExecutionOrder::OrderKeyNotInTable` (`run`'s submit) rides `order.not_sent`
    // but declares Refused: vike-execution's.
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
    // the order's no-epic refusal says the facts source's words
    let why = || "ig: no kept row names `X`".to_string();
    assert_eq!(
        RefusalIgSymbol::NoEpicNotSent { why: why() }.to_string(),
        RefusalIgSymbol::NoEpic { why: why() }.to_string()
    );
    assert!(RefusalIgSymbol::NoEpicNotSent { why: why() }.checked_error().is_some());
}

/// **Every link note renders back to the words `crate::account::venue_link` wrote before it was typed** (decision
/// 0319; the observe spec's §3 row L): at the edges its holes take (`WORDS`; statuses 0, 200, 403 and `u16::MAX`), its
/// checked code is its code, and its `Display` and a screen's words (`vike_execution::testing::said`, through the
/// generated table) are the old `format!`'s (`{which}: {why}` over each lane's name) or literal's, kept here; every id
/// is built.
#[test]
fn every_link_note_renders_back_to_its_words() {
    use NoteIgLink as N;
    let mut built = std::collections::BTreeSet::new();
    let mut renders = |note: N, old: &str| {
        assert_eq!(note.checked_error(), Some(note.error_code()), "{note:?}");
        assert_eq!(note.to_string(), old, "{note:?}: its words are the old ones");
        let screen = vike_execution::testing::said(Some(&note.error_code()), "<not in the table>");
        assert_eq!(screen, old, "{note:?}: a screen's words");
        built.insert(note.id().word());
    };
    let order = |why: &str| format!("the order session: {why}");
    for words in WORDS.map(str::to_string) {
        let login = format!("the order session's login failed: {words}");
        renders(N::LoginLost { words: words.clone() }, &login);
        let unanswered = order(&format!("IG did not answer its last call ({words})"));
        renders(N::CallUnanswered { message: words.clone() }, &unanswered);
        let unreached = order(&format!("IG's login could not be reached for a re-login ({words})"));
        renders(N::ReloginUnreached { words: words.clone() }, &unreached);
        for status in [0, 200, 403, u16::MAX] {
            let empty = order(&format!(
                "IG answered the re-login without a usable session (HTTP {status}: {words})"
            ));
            renders(N::ReloginNoSession { status, words: words.clone() }, &empty);
            let refused = order(&format!("IG refused the re-login (HTTP {status}: {words})"));
            renders(N::ReloginRefused { status, words: words.clone() }, &refused);
        }
        let failed = order(&format!("the re-login failed ({words})"));
        renders(N::ReloginFailed { words: words.clone() }, &failed);
        renders(N::StreamLost { words: words.clone() }, &format!("the trade stream: {words}"));
    }
    let tokens = order("IG refused its tokens (HTTP 401) and a re-login did not cure it");
    renders(N::TokensRefused, &tokens);
    for status in [0, 502, u16::MAX] {
        let ambiguous = order(&format!("IG's gateway answered its last call with HTTP {status}"));
        renders(N::GatewayAmbiguous { status }, &ambiguous);
    }
    let effects = [
        (
            N::NoLoginAgain,
            "every order is refused, and nothing logs this session in again until the account's \
             `account.active` is set off and on",
        ),
        (
            N::NextOrderStillSent,
            "the next order is still sent, and IG did not answer this session's last call, so it may \
             not answer that one either",
        ),
        (
            N::ReloginOnNextOrder,
            "the next order is still sent, and IG's 401 to it tries the re-login once more",
        ),
        (
            N::StreamRedialing,
            "orders still go out on the order session; working-order fills and venue-side \
             cancels arrive when the bridge has the trade stream back (it redials by itself), \
             and its snapshot re-delivers what the gap held",
        ),
        (
            N::StreamGaveUp,
            "orders still go out on the order session; working-order fills and venue-side \
             cancels will NOT arrive: nothing redials the trade stream until the account's \
             `account.active` is set off and on",
        ),
    ];
    for (note, old) in effects {
        renders(note, old);
    }
    let every: std::collections::BTreeSet<_> =
        NoteIgLinkId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(built, every, "every id is built");
}
