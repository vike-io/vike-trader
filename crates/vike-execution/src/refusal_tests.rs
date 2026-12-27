//! **Every refusal this crate builds renders back to its words** (decision 0319): the gate's `RefusalExecutionRisk`
//! (`vike_risk`'s, decision 0322), whose
//! `error` the gate's figure lanes build directly ([`RefusalExecutionRisk::code`], the owner's Q2 of 2026-12-11, so
//! THIS suite is the proof it renders), `crate::execution_engine::RefusalExecutionOrder` and
//! `crate::rebalance::RebalanceBroken`, each variant built here and its `checked_error()` asserted, plus the words
//! each literal took over, byte for byte, from the `format!` it replaced.
//!
//! ⚠ A `.2` hole (`CashOverbuy`, `OverAccountExposure`) is tested with finite figures only: a non-finite figure
//! travels as a text, which the renderer does not write under a spec yet (the producers plan's PR A).

use crate::execution_engine::{
    ADJUSTABLE_MODIFY_REASON, JOURNAL_CANNOT_WRITE_REASON, MIT_PRICE_MODIFY_REASON,
    MODIFY_LIFETIME_UNKNOWN_REASON, MODIFY_UNSUPPORTED_REASON, RefusalExecutionOrder,
    RefusalExecutionOrderId, TRAILING_MODIFY_REASON, TRIGGER_MODIFY_NO_TRIGGER_REASON,
    TRIGGER_MODIFY_UNSUPPORTED_REASON,
};
use crate::rebalance::RebalanceBroken;
use vike_marketdata::Symbol;
use vike_model::RefusalOrderDenial;
use vike_risk::RefusalExecutionRisk;

/// Figures a plain `{x}` hole must render as `Display` writes them.
const EDGES: [f64; 8] = [0.0, -0.0, 3.0, 0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// Finite figures a `{x:.2}` hole renders.
const FINITE: [f64; 5] = [0.0, -0.0, 2.345, 1e15, -7.005];

/// Symbols a leg names: plain, with a slash, non-ASCII.
fn symbols() -> [Symbol; 3] {
    [Symbol::new("BTCUSDT"), Symbol::new("ETH/USD"), Symbol::new("ЖЁЛТЫЙ-PERP")]
}

/// `refusal`'s error, which a screen renders back into exactly its words, and the one the lane builds.
fn renders(refusal: &RefusalExecutionRisk) {
    let checked = refusal.checked_error();
    assert!(checked.is_some(), "{refusal:?} does not render back to {:?}", refusal.to_string());
    match refusal {
        RefusalExecutionRisk::Plain { denial } => {
            assert_eq!(
                Some(refusal.code()),
                denial.checked_error(),
                "a plain lane's is its denial's"
            );
            assert_eq!(refusal.to_string(), denial.to_string());
        }
        _ => assert_eq!(
            Some(refusal.code()),
            checked,
            "{refusal:?}: the lane's code is the checked one"
        ),
    }
}

/// Every figure variant, at every edge its holes take, renders back to its words; the words are the ones its `format!`
/// wrote before (the old spelling, inline), and each names the lane it refuses on.
#[test]
fn every_risk_refusal_renders_back_to_its_words() {
    use RefusalExecutionRisk as R;
    for free in EDGES {
        for qty in EDGES {
            let r = R::CashOversell { free, qty };
            renders(&r);
            let old = format!(
                "{}: it has {free}, this sells {qty}; nothing was sent",
                RefusalOrderDenial::CashOversell
            );
            assert_eq!(r.to_string(), old);
            assert_eq!(r.denial(), RefusalOrderDenial::CashOversell);
            let over =
                R::MountLeverageOver { gross_notional_after: free, cap: qty, sizing_equity: free };
            renders(&over);
            assert_eq!(
                over.to_string(),
                format!(
                    "{}: this order takes the mount's gross notional, with the mount's resting orders, to \
                     {free}, past {qty} times its account's sizing equity of {free}; an opening order is \
                     refused, a reduce is not",
                    RefusalOrderDenial::OverMountLeverage
                )
            );
            assert_eq!(over.denial(), RefusalOrderDenial::OverMountLeverage);
        }
    }
    for free in FINITE {
        for cost in FINITE {
            let r = R::CashOverbuy { free, cost };
            renders(&r);
            let old = format!(
                "{}: it has {free:.2}, this costs {cost:.2}; nothing was sent",
                RefusalOrderDenial::CashOverbuy
            );
            assert_eq!(r.to_string(), old);
            let r = R::OverAccountExposure { projected: free, cap: cost };
            renders(&r);
            let old = format!(
                "{} (projected {free:.2} > max_account_exposure {cost:.2})",
                RefusalOrderDenial::OverAccountExposure
            );
            assert_eq!(r.to_string(), old);
            assert_eq!(r.denial(), RefusalOrderDenial::OverAccountExposure);
        }
    }
    let unpriced = R::MountLeverageUnpriced;
    renders(&unpriced);
    assert_eq!(
        unpriced.to_string(),
        format!(
            "{}: this order's value cannot be known (no price of its own and no mark on its \
             instrument), so the mount's leverage cannot be judged; an opening order is refused, a reduce is not",
            RefusalOrderDenial::OverMountLeverage
        )
    );
    assert_eq!(unpriced.denial(), RefusalOrderDenial::OverMountLeverage);
    renders(&R::MountStopped);
    assert_eq!(
        R::MountStopped.to_string(),
        "mount-stopped: the mount's not-active policy `stop` stopped it, so it opens nothing until the operator \
         resumes it (`vike-trader trade strategy resume`); a covered reduce passes (decision 0305)"
    );
    assert_eq!(R::MountStopped.denial(), RefusalOrderDenial::MountStopped);
    renders(&R::AccountExposureUnpriced);
    assert_eq!(
        R::AccountExposureUnpriced.to_string(),
        format!(
            "{} (an open position or live order on this account has no price yet, so max_account_exposure cannot \
             be judged)",
            RefusalOrderDenial::AccountExposureUnpriced
        )
    );
    for symbol in symbols() {
        let r = R::RepeatedLegSymbol { symbol };
        renders(&r);
        assert_eq!(r.to_string(), format!("{} ({symbol})", RefusalOrderDenial::RepeatedLegSymbol));
        for qty in EDGES {
            let r = R::LegOffGridQty { symbol, qty, admitted: qty };
            renders(&r);
            assert_eq!(
                r.to_string(),
                format!(
                    "leg {symbol}: {} ({qty} is not a lot multiple; the grid takes {qty})",
                    RefusalOrderDenial::LegOffGridQty
                )
            );
        }
        for denial in [
            RefusalOrderDenial::LegZeroRatio,
            RefusalOrderDenial::LegNoMark,
            RefusalOrderDenial::BelowMinQty,
        ] {
            let r = R::Leg { symbol, refusal: Box::new(R::Plain { denial }) };
            renders(&r);
            assert_eq!(r.to_string(), format!("leg {symbol}: {denial}"));
            assert_eq!(r.denial(), denial);
        }
        let oversold =
            R::Leg { symbol, refusal: Box::new(R::CashOversell { free: 2.0, qty: 3.0 }) };
        renders(&oversold);
        assert_eq!(oversold.denial(), RefusalOrderDenial::CashOversell);
    }
    let parent = R::EmulatedParent {
        refusal: Box::new(R::OverAccountExposure { projected: 2.0, cap: 1.0 }),
    };
    renders(&parent);
    assert!(
        parent
            .to_string()
            .starts_with("EMULATED_PARENT_DENIED: the pre-trade gate refuses it whole: ")
    );
    assert_eq!(parent.denial(), RefusalOrderDenial::OverAccountExposure);
    // the account rules' open-risk ceiling (`vike_risk::account_rules`), both refusals the drain's
    for open in FINITE {
        for cap in FINITE {
            let r = R::OpenRiskFull { open, cap };
            renders(&r);
            assert!(r.to_string().starts_with("open-risk-full: "), "{r}");
            assert_eq!(r.denial(), RefusalOrderDenial::OpenRiskFull);
        }
    }
    renders(&R::OpenRiskUnpriced);
    assert_eq!(R::OpenRiskUnpriced.denial(), RefusalOrderDenial::OpenRiskFull);
    // the gate's first lane, a price, trigger or size that is no finite number: the terms' own words and id
    use vike_model::RefusalOrderTerms as Terms;
    for x in EDGES {
        let kinds = |x| {
            [
                Terms::PriceNotFinite { price: x },
                Terms::TriggerPriceNotFinite { trigger_price: x },
                Terms::QuantityNotFinite { qty: x },
            ]
        };
        for (terms, said) in kinds(x).into_iter().zip(kinds(x)) {
            let r = R::Terms { terms: Box::new(terms) };
            renders(&r);
            assert_eq!(r.to_string(), said.to_string());
            assert_eq!(r.shown_id(), said.shown_id());
            assert_eq!(r.denial(), RefusalOrderDenial::BrokenTerms);
        }
    }
    // the gate's reduce-only floor: a position under one lot stays
    for position in EDGES {
        for lot in EDGES {
            let r = R::ReduceOnlyOvershoot { position, lot };
            renders(&r);
            assert!(r.to_string().starts_with("reduce-only-overshoot: "), "{r}");
            assert_eq!(r.denial(), RefusalOrderDenial::ReduceOnlyOvershoot);
        }
    }
    // the venue's banded price grid (an IBKR market rule), the gate's band lane
    for price in EDGES {
        for tick in EDGES {
            let r = R::BrokenTerms { price, tick };
            renders(&r);
            assert!(r.to_string().starts_with("price-off-band: "), "{r}");
            assert_eq!(r.denial(), RefusalOrderDenial::BrokenTerms);
        }
    }
}

/// Every denial a lane answers in its word alone renders as `Plain`, its code its denial's own.
#[test]
fn every_plain_lane_renders_as_its_denial() {
    for id in vike_model::RefusalOrderDenialId::ALL {
        let denial = RefusalOrderDenial::of_id(id);
        let plain = RefusalExecutionRisk::Plain { denial };
        renders(&plain);
        assert_eq!(plain.denial(), denial);
    }
}

/// The engine's own refusals: each venue-prefixed literal is `"{venue}: "` and the constant other crates match, and
/// every variant renders back to its words, a modify the gate refused with the gate's refusal inside it.
#[test]
fn every_engine_refusal_renders_back_to_its_words() {
    use RefusalExecutionOrder as O;
    use RefusalExecutionOrderId as I;
    for (id, words) in [
        (I::ModifyUnsupported, MODIFY_UNSUPPORTED_REASON),
        (I::ModifyLifetimeUnknown, MODIFY_LIFETIME_UNKNOWN_REASON),
        (I::MitPriceModify, MIT_PRICE_MODIFY_REASON),
        (I::TrailingModify, TRAILING_MODIFY_REASON),
        (I::AdjustableModify, ADJUSTABLE_MODIFY_REASON),
        (I::TriggerModifyNoTrigger, TRIGGER_MODIFY_NO_TRIGGER_REASON),
        (I::ModifyJournalCannotWrite, JOURNAL_CANNOT_WRITE_REASON),
        (I::TriggerModifyUnsupported, TRIGGER_MODIFY_UNSUPPORTED_REASON),
    ] {
        assert_eq!(id.template(), format!("{{venue}}: {words}"), "{id:?}");
    }
    for venue in [vike_model::Venue::Binance, vike_model::Venue::Bybit, vike_model::Venue::Ibkr] {
        for refusal in [
            O::ModifyUnsupported { venue },
            O::ModifyLifetimeUnknown { venue },
            O::MitPriceModify { venue },
            O::TrailingModify { venue },
            O::AdjustableModify { venue },
            O::TriggerModifyNoTrigger { venue },
            O::ModifyJournalCannotWrite { venue },
            O::TriggerModifyUnsupported { venue },
        ] {
            // the engine's producers build it directly (`error_code()`, no words beside it): the code the check returns
            assert_eq!(Some(refusal.error_code()), refusal.checked_error(), "{refusal:?}");
            assert!(refusal.to_string().starts_with(&format!("{venue}: ")), "{refusal}");
        }
        // A door's `Err` the client did not send, in the words the engine's `format!` wrote before it was typed.
        for why in ["no session", "the venue link is down: reconnecting", ""] {
            let refusal = O::ModifyClientNotSent { venue, why };
            assert_eq!(refusal.to_string(), format!("{venue}: {why}"));
            assert_eq!(Some(refusal.error_code()), refusal.checked_error(), "{refusal:?}");
            let refusal = O::ClientNotSent { why };
            assert_eq!(refusal.to_string(), why);
            assert_eq!(Some(refusal.error_code()), refusal.checked_error(), "{refusal:?}");
        }
    }
    for refusal in
        [O::JournalCannotWrite, O::ReplaceNotResting, O::ReplaceNothingLeft, O::OrderKeyNotInTable]
    {
        assert_eq!(Some(refusal.error_code()), refusal.checked_error(), "{refusal:?}");
    }
    assert_eq!(O::OrderKeyNotInTable.to_string(), crate::execution_engine::ORDER_KEY_NOT_IN_TABLE);
    for inner in [
        RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::Halted },
        RefusalExecutionRisk::CashOversell { free: 1.0, qty: f64::NAN },
        RefusalExecutionRisk::CashOverbuy { free: 10.0, cost: 12.5 },
        RefusalExecutionRisk::MountLeverageOver {
            gross_notional_after: 3.0,
            cap: 2.0,
            sizing_equity: 1.0,
        },
    ] {
        let words = format!("risk: {inner}");
        let refusal = O::ModifyRisk { refusal: inner };
        assert_eq!(refusal.to_string(), words);
        // the gate's modify lane builds it directly (`publish_modify_risk`): the code the check returns
        assert_eq!(Some(refusal.error_code()), refusal.checked_error(), "{refusal:?}");
    }
}

/// What the write each engine refusal `id` refuses DID, with the `RefusalOrderId` every producer sets beside it when
/// one does, one line of reason per row. ⚠ EXHAUSTIVE, no `_` arm: a new variant does not compile until it is judged
/// here.
fn did(
    id: RefusalExecutionOrderId,
) -> (vike_utility::errors::FailureOutcome, Option<vike_model::RefusalOrderId>) {
    use RefusalExecutionOrderId as I;
    use vike_model::RefusalOrderId as R;
    use vike_utility::errors::FailureOutcome::{NotSent, OutcomeUnknown, Refused};
    match id {
        // a modify the venue has no form for: refused before it is sent
        I::ModifyUnsupported => (NotSent, Some(R::VenueCapability)),
        // a modify that would send a lifetime nothing remembers: not sent
        I::ModifyLifetimeUnknown => (NotSent, Some(R::VenueCapability)),
        // a price modify of a market-if-touched order, which has none: not sent
        I::MitPriceModify => (NotSent, Some(R::VenueCapability)),
        // a resting trailing order is not changed in place: not sent
        I::TrailingModify => (NotSent, Some(R::VenueCapability)),
        // an adjustable stop's price is not changed: not sent
        I::AdjustableModify => (NotSent, Some(R::VenueCapability)),
        // a trigger modify of an order with no trigger to move: not sent
        I::TriggerModifyNoTrigger => (NotSent, Some(R::VenueCapability)),
        // a trigger modify the adapter cannot do in place (the trait's default and the gatewayhub's): not sent
        I::TriggerModifyUnsupported => (NotSent, Some(R::VenueCapability)),
        // the journal could not record the modify, or the order: nothing that can open risk leaves
        I::ModifyJournalCannotWrite | I::JournalCannotWrite => {
            (NotSent, Some(R::JournalCannotWrite))
        }
        // a key the door's session table did not give: nothing was sent
        I::OrderKeyNotInTable => (NotSent, Some(R::NotSent)),
        // a door's `Err`: the client did not send it (the modify doors set `VenueCapability` or `NotSent`, alike)
        I::ClientNotSent | I::ModifyClientNotSent => (NotSent, Some(R::NotSent)),
        // our gate or a spot cash rule refused the modify: it never left (its event carries the denial's id)
        I::ModifyRisk => (NotSent, None),
        // a cancel-then-new modify of an order that does not rest: the modify's refusal (`amend_refused`)
        I::ReplaceNotResting => (Refused, Some(R::ModifyRefused)),
        // a cancel-then-new modify with nothing left to place: the modify's refusal (`amend_refused`)
        I::ReplaceNothingLeft => (Refused, Some(R::ModifyRefused)),
        // the venue or our gate refused the replacement: the modify ended refused (`amend_refused`)
        I::ModifyReplacementRefused
        | I::ModifyReplacementRefusedGone
        | I::ModifyReplacementRefusedBare
        | I::ModifyReplacementRefusedBareGone => (Refused, Some(R::ModifyRefused)),
        // a modify ending with no typed refusal (`ModifyEnd::ending`): refused, or ended with nothing left to move
        I::ModifyReplacementRefusedUnstated
        | I::ModifyReplacementRefusedUnstatedGone
        | I::ModifyOldFilled
        | I::ModifyOldFilledReplacementCancelled
        | I::ModifyOldGone
        | I::ModifyOldGoneReplacementCancelled
        | I::ModifyNewGone
        | I::ModifyBothGone
        | I::ModifyGoneNothingLeft => (Refused, Some(R::ModifyRefused)),
        // a modify the venue did not answer in time: what rests is not known until the open orders are read
        I::ModifyReplacementSilent
        | I::ModifyReplacementSilentGone
        | I::ModifyOldNotCancelled
        | I::ModifyCancelUnconfirmed
        | I::ModifyResumeUnconfirmed
        | I::ModifyWithdrawnUnproven => (OutcomeUnknown, None),
        // an emulated parent is never modified: the node refuses it, nothing is sent (no event carries an id)
        I::EmulatedModify => (NotSent, None),
    }
}

/// Every engine refusal declares what its write did ([`did`]), and where its producers set an `RefusalOrderId` beside
/// it, what that id said (`failure_outcome()`, pinned by `vike-model`), so an error that stands alone means what the id
/// meant.
#[test]
fn every_engine_refusal_declares_what_its_write_did() {
    use vike_utility::errors::FailureOutcome;
    for id in RefusalExecutionOrderId::ALL {
        let (outcome, old) = did(id);
        assert_eq!(id.failure_outcome(), outcome, "{id:?}");
        if let Some(old) = old {
            assert_eq!(old.failure_outcome(), outcome, "{id:?} says what its old id said");
        }
    }
    assert_eq!(
        RefusalExecutionOrderId::OrderKeyNotInTable.failure_outcome(),
        FailureOutcome::NotSent
    );
    assert_eq!(
        RefusalExecutionOrderId::TriggerModifyUnsupported.failure_outcome(),
        FailureOutcome::NotSent
    );
}

/// A rebalance refused whole: every variant renders back to the words its hand-written `Display` wrote.
#[test]
fn every_broken_rebalance_renders_back_to_its_words() {
    use RebalanceBroken as B;
    let leg = Symbol::new("SOLUSDT");
    for (broken, words) in [
        (B::NoLegs, "it names no leg".to_string()),
        (B::DuplicateLeg { leg }, format!("it names {leg} twice")),
        (B::WeightNotFinite { leg }, format!("the weight of {leg} is not a number")),
        (
            B::ShortCashLeg { leg },
            format!("{leg} is a spot leg, and a spot account cannot be short"),
        ),
        (
            B::TwoAccounts { leg },
            format!("{leg} trades on another account than its first leg (one account a rebalance)"),
        ),
        (B::PositionNotFinite { leg }, format!("the position of {leg} is not a number")),
        (B::NoEquity, "the equity is not a positive number".to_string()),
        (
            B::BrokenBook { field: "commission_rate" },
            "the book's commission_rate is not a usable number".to_string(),
        ),
        (
            B::CountBars,
            "a mount on trade-count bars rebalances nothing yet: run the rebalance on time bars"
                .to_string(),
        ),
        (B::Undeclared { leg }, format!("{leg} is not a symbol this mount declared")),
    ] {
        assert_eq!(broken.to_string(), words);
        assert!(broken.checked_error().is_some(), "{broken:?}");
    }
}

/// `testing::figure` reads a float param by its name in the generated directory, and `None` for a name the id has not.
#[test]
fn a_figure_is_read_by_its_param_name() {
    let code = RefusalExecutionRisk::OverAccountExposure { projected: 12.5, cap: 10.0 }.code();
    assert_eq!(crate::testing::figure(&code, "projected"), Some(12.5));
    assert_eq!(crate::testing::figure(&code, "cap"), Some(10.0));
    assert_eq!(crate::testing::figure(&code, "base"), None);
}
