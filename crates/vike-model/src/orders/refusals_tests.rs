//! The two order vocabularies: every id is unique, `order.`-dotted and read back exactly; every denial's
//! literal is the bytes its producer writes, in the module doc's three shapes; the published ids the
//! status refusals took over keep their spelling.

use super::{
    RefusalOrder, RefusalOrderDenial, RefusalOrderDenialId, RefusalOrderId, RefusalOrderList,
    RefusalOrderListId, RefusalOrderTerms, RefusalOrderTermsId,
};
use crate::orders::order::{ComboErrorId, OrderPegAnchor, OrderType, TimeInForce};

#[test]
fn every_order_id_is_unique_dotted_and_reads_back() {
    let ids: Vec<&str> = RefusalOrderDenialId::WORDS
        .iter()
        .chain(RefusalOrderId::WORDS.iter())
        .chain(RefusalOrderTermsId::WORDS.iter())
        .chain(ComboErrorId::WORDS.iter())
        .copied()
        .collect();
    let mut seen = std::collections::HashSet::new();
    for id in &ids {
        assert!(id.starts_with("order."), "{id}");
        assert!(id.bytes().all(|b| b.is_ascii_lowercase() || b == b'.' || b == b'_'), "{id}");
        assert!(seen.insert(*id), "{id} is declared twice");
    }
    for id in RefusalOrderDenialId::ALL {
        assert_eq!(RefusalOrderDenialId::from_word(id.word()), Some(id));
    }
    for id in RefusalOrderId::ALL {
        assert_eq!(RefusalOrderId::from_word(id.word()), Some(id));
    }
    for id in RefusalOrderTermsId::ALL {
        assert_eq!(RefusalOrderTermsId::from_word(id.word()), Some(id));
    }
    assert_eq!(RefusalOrderId::from_word("order.some_later_id"), None);
}

/// `RefusalOrder::of_id` is the refusal its id names, for every id.
#[test]
fn a_refusal_is_the_one_its_id_names() {
    for id in RefusalOrderId::ALL {
        assert_eq!(RefusalOrder::of_id(id).id(), id);
    }
}

/// What an event carrying each [`RefusalOrderId`] meant, which an error that replaces the id declares too: never sent
/// (`not_sent`, `venue_capability`, `journal_cannot_write`), maybe at the venue (`outcome_unknown`), or refused there
/// (`venue_refused`, `amend_refused`).
#[test]
fn each_order_refusal_id_says_what_happened() {
    use vike_utility::errors::FailureOutcome as F;
    for (id, outcome) in [
        (RefusalOrderId::NotSent, F::NotSent),
        (RefusalOrderId::VenueCapability, F::NotSent),
        (RefusalOrderId::JournalCannotWrite, F::NotSent),
        (RefusalOrderId::OutcomeUnknown, F::OutcomeUnknown),
        (RefusalOrderId::VenueRefused, F::Refused),
        (RefusalOrderId::ModifyRefused, F::Refused),
    ] {
        assert_eq!(id.failure_outcome(), outcome, "{id:?}");
    }
    assert_eq!(RefusalOrderId::ALL.len(), 6, "a new id states its outcome above");
}

/// Every [`RefusalOrderTerms`] says `NotSent`, as the id each venue's terms refusal carried did (`order.not_sent`: okx's
/// and binance's checks before the wire, ibkr's carrier): the terms are judged before anything is sent. The paper book
/// sets `order.venue_refused` beside its own (`vike_paper`'s `refusals_tests.rs` says why that is no exception).
#[test]
fn every_order_terms_refusal_is_not_sent() {
    for id in RefusalOrderTermsId::ALL {
        assert_eq!(id.failure_outcome(), RefusalOrderId::NotSent.failure_outcome(), "{id:?}");
    }
}

/// Every [`RefusalOrderTerms`] variant, built at edge values (`NaN`, `±inf`, `-0.0`, `1e300`, the integer extremes, an
/// unknown order word that is empty or not ASCII), renders back to its own words from its id and params alone
/// (`checked_error()`: `render(error) == reason`), and every id is built here.
#[test]
fn every_order_terms_refusal_renders_back_to_its_words() {
    use RefusalOrderTerms as R;
    let floats = [0.0, -0.0, -1.0, 1.5, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    let ints = [0, -1, i64::MIN, i64::MAX];
    let mut kinds = OrderType::KNOWN.to_vec();
    kinds.extend(["", "stop_market", "стоп"].map(|w| OrderType::Unrecognized(w.to_string())));
    let mut all = vec![R::GtdWithoutExpiry, R::SweepPostOnly, R::DiscretionPostOnly];
    for &tif in TimeInForce::ALL {
        all.extend([
            R::ExpiryOffGtd { tif },
            R::LifetimeOffEngine { tif },
            R::AttributeAuction { tif },
            R::AllOrNoneAtOnce { tif },
        ]);
        for order_type in &kinds {
            let order_type = order_type.clone();
            all.push(R::AuctionOffKind { tif, order_type: order_type.clone() });
            all.push(R::LifetimeOffLimit { tif, order_type });
        }
    }
    for a in ints {
        all.push(R::ReleaseOffEngine { at: a });
        for b in ints {
            all.extend([
                R::GtdExpiryPast { deadline: a, now_ms: b },
                R::ReleasePast { at: a, now_ms: b },
                R::GtdBeforeRelease { deadline: a, at: b },
            ]);
        }
    }
    for x in floats {
        all.extend([
            R::PriceNotFinite { price: x },
            R::TriggerPriceNotFinite { trigger_price: x },
            R::QuantityNotFinite { qty: x },
            R::LimitOffsetNotFinite { limit_offset: x },
            R::PegOffsetNotFinite { offset: x },
            R::TrailPercentNotFinite { trail_percent: x },
            R::TrailNotFinite { trail: x },
            R::DisplayNegative { display: x },
            R::DiscretionNotPositive { amount: x },
            R::AdjustLevelNotPositive { at: x },
            R::AdjustTargetNotPositive { to: x },
        ]);
        for y in floats {
            all.extend([
                R::DisplayHidesNothing { display: x, qty: y },
                R::AdjustLevelUnprotected { at: x, stop: y },
                R::AdjustTargetFar { to: x, at: y },
            ]);
        }
        for order_type in &kinds {
            let o = || order_type.clone();
            all.extend([
                R::PegStatesPrice { order_type: o(), price: x },
                R::PegStatesTriggerPrice { order_type: o(), trigger_price: x },
                R::MarketToLimitPrice { order_type: o(), price: x },
                R::LimitOffsetOffTrailing { order_type: o(), limit_offset: x },
                R::TrailPercentOffTrailing { order_type: o(), trail_percent: x },
                R::LimitPriceNotPositive { price: x, order_type: o() },
                R::TrailingTakeProfitPrice { order_type: o(), price: x },
                R::TrailingPrice { order_type: o(), price: x },
                R::TrailPercentOutOfRange { trail_percent: x, order_type: o() },
                R::TrailingTakeProfitActivation { order_type: o(), activation: x },
                R::ActivationNotPositive { activation: x, order_type: o() },
                R::LimitOffsetNegative { limit_offset: x, order_type: o() },
            ]);
        }
    }
    for order_type in &kinds {
        let o = || order_type.clone();
        all.extend([
            R::AtOpenOffKind { order_type: o() },
            R::PegNeeded { order_type: o() },
            R::TriggerPriceNeeded { order_type: o() },
            R::LimitPriceNeeded { order_type: o() },
            R::TrailTwice { order_type: o() },
            R::TrailNeeded { order_type: o() },
            R::LimitOffsetNeeded { order_type: o() },
            R::DisplayOffLimit { order_type: o() },
            R::AttributeOffLimit { order_type: o() },
            R::AdjustOffStop { order_type: o() },
        ]);
        for anchor in OrderPegAnchor::ALL {
            all.push(R::PegOffPegged { order_type: o(), anchor });
        }
    }
    // the target's refusal is any of the terms rule's, carried whole
    let carried: Vec<R> =
        all.iter().map(|inner| R::AdjustTarget { why: Box::new(inner.clone()) }).collect();
    all.extend(carried);
    let mut built = std::collections::BTreeSet::new();
    for refusal in &all {
        let code = refusal.checked_error();
        assert_eq!(
            code,
            Some(refusal.error_code()),
            "{refusal:?} does not render back to {refusal}"
        );
        built.insert(refusal.id().word());
    }
    let every: std::collections::BTreeSet<&str> =
        RefusalOrderTermsId::WORDS.iter().copied().collect();
    assert_eq!(built, every, "every variant is built above");
}

/// A pegged order's refusal names the anchors in its literal: they are `OrderPegAnchor::accepted_words`, which the
/// peg's reader refuses an unknown word with too.
#[test]
fn the_peg_refusal_names_every_anchor() {
    let template = RefusalOrderTermsId::PegNeeded.template();
    assert!(template.contains(&format!("({})", OrderPegAnchor::accepted_words())), "{template}");
}

/// Every denial's literal, byte for byte: a gate's word is the `reason` of every `OrderDenied` an older journal
/// holds, the `OrderDrop.reason` of every results JSON and the key `vike_analytics`' zero-trade report groups
/// by; a status refusal's is the head its producer writes; a drain refusal's is the module doc's shape.
#[test]
fn the_denial_words_are_the_bytes_their_producers_write() {
    let words: Vec<String> = [
        RefusalOrderDenial::InvalidSide,
        RefusalOrderDenial::Halted,
        RefusalOrderDenial::HaltFile,
        RefusalOrderDenial::ReduceOnly,
        RefusalOrderDenial::ReduceOnlyOvershoot,
        RefusalOrderDenial::NonPositiveSize,
        RefusalOrderDenial::QuoteRateStale,
        RefusalOrderDenial::NoMarkForMountedSymbol,
        RefusalOrderDenial::PriceCollar,
        RefusalOrderDenial::BelowMinQty,
        RefusalOrderDenial::NoReferencePrice,
        RefusalOrderDenial::BelowMinNotional,
        RefusalOrderDenial::OverMaxNotional,
        RefusalOrderDenial::OverMaxExposure,
        RefusalOrderDenial::AccountExposureUnpriced,
        RefusalOrderDenial::OverAccountExposure,
        RefusalOrderDenial::InsufficientMargin,
        RefusalOrderDenial::ImpactOverSlippageBudget,
        RefusalOrderDenial::ImpactNotFillable,
        RefusalOrderDenial::RateLimited,
        RefusalOrderDenial::NotACombo,
        RefusalOrderDenial::RepeatedLegSymbol,
        RefusalOrderDenial::LegZeroRatio,
        RefusalOrderDenial::LegNoMark,
        RefusalOrderDenial::LegOffGridQty,
        RefusalOrderDenial::SymbolNotAdmitted,
        RefusalOrderDenial::CashOversell,
        RefusalOrderDenial::CashOverbuy,
        RefusalOrderDenial::OverMountLeverage,
        RefusalOrderDenial::AccountNotRunning,
        RefusalOrderDenial::OrdersHeld,
        RefusalOrderDenial::AccountStopped,
        RefusalOrderDenial::GatewayLinkDown,
        RefusalOrderDenial::VenueLinkDown,
        RefusalOrderDenial::MountBudgetLatch,
        RefusalOrderDenial::AwaitingFirstBalance,
        RefusalOrderDenial::AwaitingReconcile,
        RefusalOrderDenial::StrategyRefused,
        RefusalOrderDenial::TagBusy,
        RefusalOrderDenial::BrokenTerms,
        RefusalOrderDenial::InputHold,
        RefusalOrderDenial::MountStopped,
        RefusalOrderDenial::RestoredTag,
        RefusalOrderDenial::UndeclaredSymbol,
        RefusalOrderDenial::BrokenList,
        RefusalOrderDenial::BrokenCombo,
        RefusalOrderDenial::BrokenRebalance,
        RefusalOrderDenial::RebalanceChild,
        RefusalOrderDenial::NoSuchOrder,
        RefusalOrderDenial::Unstated,
        RefusalOrderDenial::VolumeCap,
        RefusalOrderDenial::LatencyReject,
        RefusalOrderDenial::OpenRiskFull,
        RefusalOrderDenial::MountHoldsShare,
        RefusalOrderDenial::MountUnmounting,
        RefusalOrderDenial::OverOpenPositions,
        RefusalOrderDenial::OverOpenLong,
        RefusalOrderDenial::OverOpenShort,
        RefusalOrderDenial::WarmingUp,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();
    assert_eq!(
        words,
        [
            "invalid-side",
            "halted",
            "halted: HALT file present",
            "reduce-only",
            "reduce-only-overshoot",
            "non-positive-size",
            "quote-rate-stale",
            "no-mark-for-mounted-symbol",
            "price-collar",
            "below-min-qty",
            "no-reference-price",
            "below-min-notional",
            "over-max-notional",
            "over-max-exposure",
            "account-exposure-unpriced",
            "over-account-exposure",
            "insufficient-margin",
            "impact-over-slippage-budget",
            "impact-not-fillable",
            "rate-limited",
            "not-a-combo",
            "repeated-leg-symbol",
            "zero-ratio",
            "no-mark",
            "off-grid-qty",
            "symbol-not-admitted",
            "a spot account cannot sell more than it holds",
            "a spot account cannot buy more than its free cash pays for, the commission included",
            "over-mount-leverage",
            "account-not-running",
            "this account's orders are held at its arming",
            "ACCOUNT_NOT_RUNNING",
            "gateway-link-down",
            "venue-link-down",
            "mount-budget-latch",
            "awaiting-first-balance",
            "awaiting-reconcile",
            "the strategy refused its own order",
            "is busy: modify it, or cancel it first",
            "the order's terms cannot be placed as stated",
            "input-stale",
            "mount-stopped",
            "restart: a restored order still holds this tag until the first reconcile pass",
            "undeclared symbol",
            "the order list cannot be built as stated",
            "the combo cannot be built as stated",
            "the rebalance cannot be worked as stated",
            "the rebalance child belongs to the rebalance law; to change it, cancel the rebalance",
            "no such order: the id names no order this node holds",
            "unstated",
            "volume_cap",
            "latency_reject",
            "open-risk-full",
            "stop-strategy-first",
            "strategy-closing",
            "over-open-positions",
            "over-open-long",
            "over-open-short",
            "warming-up",
        ]
    );
    assert_eq!(RefusalOrderDenialId::ALL.len(), words.len(), "every denial is pinned above");
}

/// The three open-position denials (RISK-10) take the places after every older one: a denial's place in
/// [`RefusalOrderDenialId::ALL`] is its lease code (`RefusalOrderDenial`'s serde on a trade lease), so 55, 56 and
/// 57, with the last older place, `MountUnmounting`'s 54, where it was.
#[test]
fn the_open_position_denials_are_appended_last() {
    use RefusalOrderDenialId as I;
    let place = |id: I| I::ALL.iter().position(|held| *held == id);
    assert_eq!(place(I::InvalidSide), Some(0));
    assert_eq!(place(I::MountUnmounting), Some(54));
    assert_eq!(place(I::OverOpenPositions), Some(55));
    assert_eq!(place(I::OverOpenLong), Some(56));
    assert_eq!(place(I::OverOpenShort), Some(57));
    for id in [I::OverOpenPositions, I::OverOpenLong, I::OverOpenShort] {
        assert_eq!(RefusalOrderDenial::of_id(id).id(), id);
    }
}

/// The warmup denial (B8) takes the place after the open-position ones: 58, its lease code, and nothing after it.
#[test]
fn the_warmup_denial_is_appended_last() {
    use RefusalOrderDenialId as I;
    let place = |id: I| I::ALL.iter().position(|held| *held == id);
    assert_eq!(place(I::OverOpenShort), Some(57));
    assert_eq!(place(I::WarmingUp), Some(58));
    assert_eq!(I::ALL.len(), 59, "nothing after it");
    assert_eq!(RefusalOrderDenial::of_id(I::WarmingUp).id(), I::WarmingUp);
}

/// A denial crosses serde as its id word and reads back as itself; an id this build does not know is
/// an error, never a guessed denial.
#[test]
fn a_denial_serializes_as_its_id_word_and_reads_back() {
    for id in RefusalOrderDenialId::ALL {
        let denial = RefusalOrderDenial::of_id(id);
        assert_eq!(denial.id(), id);
        let json = serde_json::to_string(&denial).unwrap();
        assert_eq!(json, format!("\"{}\"", id.word()));
        assert_eq!(serde_json::from_str::<RefusalOrderDenial>(&json).unwrap(), denial);
    }
    assert!(serde_json::from_str::<RefusalOrderDenial>("\"order.risk.some_later_id\"").is_err());
}

/// The published ids the status refusals took over keep their spelling, each declared once (here): the HALT
/// file's, a held account's and a stopped account's.
#[test]
fn the_published_ids_keep_their_spelling() {
    assert_eq!(RefusalOrderDenial::HaltFile.id().word(), "order.halted");
    assert_eq!(RefusalOrderDenial::OrdersHeld.id().word(), "order.orders_held");
    assert_eq!(RefusalOrderDenial::AccountStopped.id().word(), "order.account_stopped");
}

/// Every [`RefusalOrderList`] variant, at edge values (`0`, `usize::MAX`, an empty and a non-ASCII id, `NaN`, `±inf`,
/// `-0.0`, `1e300`), renders back to its own words from its id and params alone, and its words are the bytes the list
/// builder's `format!` wrote before it was typed; every id is built here and is `order.list.`-dotted.
#[test]
fn every_order_list_refusal_renders_back_to_the_builders_words() {
    use RefusalOrderList as R;
    let sizes = [0, 1, 7, usize::MAX];
    let floats = [0.0, -0.0, 0.25, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    let mut said: Vec<(R, String)> = vec![
        (R::NotTheNamedIds, "the order ids are not the ones the list's legs name".to_string()),
        (R::LadderNoTarget, "a ladder needs one take-profit target or more".to_string()),
    ];
    for n in sizes {
        for m in sizes {
            said.push((
                R::SomeLegIdsNamed { named: n, legs: m },
                format!(
                    "an order list names every leg's order id or none: {n} of its {m} legs name one"
                ),
            ));
            said.push((R::IdCount { ids: n, legs: m }, format!("{n} order ids for {m} legs")));
            said.push((R::CannotLink { leg: n, other: m }, format!("leg {n} cannot link leg {m}")));
            said.push((
                R::NotLinkedBack { leg: n, other: m },
                format!("leg {n} does not link leg {m} back with the same type"),
            ));
        }
        said.push((R::LegIdEmpty { leg: n }, format!("leg {n}'s order id is empty")));
        for id in ["S", "", "ордер-{1}"] {
            let order_client_id = crate::OrderClientId::from(id);
            said.push((
                R::LegIdTwice { leg: n, order_client_id },
                format!("leg {n}'s order id {id} is named twice"),
            ));
        }
        said.push((
            R::TooFewLegs { legs: n },
            format!("an order list needs two legs or more, it has {n}"),
        ));
        said.push((
            R::ParentNotEarlier { leg: n },
            format!("leg {n}'s parent is not an earlier leg"),
        ));
        said.push((
            R::LinkWithoutType { leg: n },
            format!("leg {n} needs OCO or OUO exactly when it links other legs"),
        ));
        said.push((R::LinkedToNothing { leg: n }, format!("leg {n} is linked to nothing")));
        for qty in floats {
            said.push((
                R::LadderTargetSize { target: n, qty },
                format!("target {n}'s size {qty} is not a finite number above zero"),
            ));
        }
    }
    for total in floats {
        for qty in floats {
            said.push((
                R::LadderTargetsPastEntry { total, qty },
                format!("the targets sum to {total}, past the entry's size {qty}"),
            ));
        }
    }
    let mut built = std::collections::HashSet::new();
    for (refusal, words) in &said {
        assert_eq!(refusal.to_string(), *words);
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal:?} renders back");
        built.insert(refusal.id());
    }
    assert_eq!(built.len(), RefusalOrderListId::ALL.len(), "every id is built here");
    for id in RefusalOrderListId::ALL {
        assert!(id.word().starts_with("order.list."), "{}", id.word());
        assert_eq!(RefusalOrderListId::from_word(id.word()), Some(id));
    }
}
