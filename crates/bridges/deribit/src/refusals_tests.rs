//! **Every deribit order refusal renders back to its words** (decision 0319): each [`RefusalDeribitOrder`] and
//! [`ComboMapError`] variant, built at the edges its holes take, has a `checked_error()` (the renderer writes its
//! `Display` byte for byte), and its `Display` is the sentence its `format!` wrote before it was typed, spelled out
//! inline here.

use super::*;
use crate::execution::combo::ComboMapError;
use crate::execution::event_mapper::{EndWord, Whose, venue_ended};
use vike_model::OrderType;

/// Words a venue (or a reader of ours) may say: empty, braces (never a hole), quotes, non-ASCII, a newline.
const WORDS: [&str; 5] =
    ["", "{words} is {not} a hole", "deribit REFUSES \"BTC-PERPETUAL\"", "ЗАКАЗ ❌", "a\nb"];

/// Figures a plain `{x}` hole must render as `Display` writes them.
const FIGURES: [f64; 7] = [-0.0, 3.0, -0.1, 1e300, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

/// Codes and hour counts at their edges.
const INTEGERS: [i64; 4] = [0, -32602, i64::MIN, i64::MAX];

fn renders(refusal: &RefusalDeribitOrder) {
    assert!(
        refusal.checked_error().is_some(),
        "{refusal:?} does not render back to {:?}",
        refusal.to_string()
    );
}

fn kinds() -> Vec<OrderType> {
    let mut kinds = OrderType::KNOWN.to_vec();
    kinds.extend(WORDS.iter().map(|w| OrderType::Unrecognized(w.to_string())));
    kinds
}

#[test]
fn every_kind_variant_renders_back_to_its_old_words() {
    for kind in kinds() {
        let order_type = || kind.clone();
        for (refusal, old) in [
            (
                RefusalDeribitOrder::KindNotBuilt { order_type: order_type() },
                format!("deribit builds no `{kind}` order; refused, never sent as a market order"),
            ),
            (
                RefusalDeribitOrder::ComboKindNotBuilt { order_type: order_type() },
                format!(
                    "deribit builds no `{kind}` combo order; refused, never sent as a market order"
                ),
            ),
            (
                RefusalDeribitOrder::TriggerNotPositive { order_type: order_type() },
                format!("deribit {} needs a positive trigger price", kind.as_str()),
            ),
            (
                RefusalDeribitOrder::TriggerOnOption { order_type: order_type() },
                format!(
                    "deribit takes no {} order on an option (trigger orders exist for futures and \
                     perpetuals only)",
                    kind.as_str()
                ),
            ),
            (
                RefusalDeribitOrder::DisplayNotLimit { order_type: order_type() },
                format!(
                    "deribit shows part of a limit order only (`display_amount`); a {kind} order with a \
                     display quantity is refused, never sent at its full size"
                ),
            ),
        ] {
            renders(&refusal);
            assert_eq!(refusal.to_string(), old);
        }
    }
}

/// **Every [`RefusalDeribitForeign`] renders back inside [`RefusalDeribitOrder::CannotSign`]** (it travels as its
/// `Error` param, never as text), and its words are the sentence `crate::execution::rest`'s `money_model_of_row`,
/// `money_model_of_mount_row`, `admits_in_words`, `context_from_row` and the row reader wrote before it was typed.
#[test]
fn every_foreign_refusal_renders_back_inside_cannot_sign() {
    use RefusalDeribitForeign as Why;
    for words in WORDS {
        let w = || words.to_string();
        let inverse = "INVERSE (its amount counts US dollars)";
        let linear = "LINEAR (its amount counts the base coin)";
        let kind = |theirs: &str, mounted: &str| {
            format!(
                "{words} is {theirs} but this account is mounted on a {mounted} instrument, and one account \
                 trades one money model; use an account mounted on a {theirs} instrument"
            )
        };
        let settle = |what: &str| {
            format!(
                "{words} settles in {words} but this account's {what} instrument settles in {words}: one wallet, \
                 one settlement currency; use an account mounted on a {words} instrument"
            )
        };
        for (why, old) in [
            (
                Why::Contract {
                    why: RefusalDeribitContract::CoinSettledOption { name: w(), settle: w() },
                },
                format!(
                    "{words} is a coin-settled option: its premium is quoted in {words}, so its notional and PnL \
                     are coin amounts that an account's one-currency ledger would book as dollars. Trade the \
                     USDC-settled options of the same underlying"
                ),
            ),
            (
                Why::ContractUnstated { name: w() },
                format!(
                    "{words}: the instrument row states no contract this build can value (a combo, or a row \
                     without its margining or settlement currency)"
                ),
            ),
            (
                Why::SpotPair { name: w() },
                format!(
                    "{words} is a spot pair: Deribit reports no position for it (a holding is only a currency \
                     balance, the same wallet that is the collateral of the coin-margined contracts), so the node \
                     could not reconcile one"
                ),
            ),
            (
                Why::NotADerivative { name: w() },
                format!(
                    "{words} is not a perpetual, a dated future or a USDC option, the instruments an account may \
                     add"
                ),
            ),
            (
                Why::Quanto { name: w() },
                format!("{words} is a quanto contract, whose notional this build does not value"),
            ),
            (
                Why::MountedOption { name: w() },
                format!("{words} is an option; an engine mounted on one adds no instrument"),
            ),
            (Why::KindInverseOnLinear { name: w() }, kind(inverse, linear)),
            (Why::KindLinearOnInverse { name: w() }, kind(linear, inverse)),
            (Why::SettleCoinOnLinear { name: w(), theirs: w(), mounted: w() }, settle("linear")),
            (Why::SettleCoinOnInverse { name: w(), theirs: w(), mounted: w() }, settle("inverse")),
            (
                Why::RowOfAnother { listed: w(), name: w() },
                format!("the venue answered the row of `{words}` when `{words}` was asked"),
            ),
            (
                Why::NoGrid { listed: w() },
                format!("{words}: the instrument row publishes no tick size or no minimum amount"),
            ),
            (
                Why::RowUnread { name: w() },
                format!(
                    "the instrument row of `{words}` could not be read from the testnet (it is not listed, or the \
                     venue could not be reached)"
                ),
            ),
        ] {
            assert_eq!(why.to_string(), old);
            let inner = why.checked_error().expect("renders back to its words");
            let refusal = RefusalDeribitOrder::CannotSign { symbol: w(), why };
            renders(&refusal);
            assert_eq!(refusal.to_string(), format!("cannot sign on `{words}`: {old}"));
            let code = refusal.checked_error().expect("renders");
            assert_eq!(
                code.params()[1],
                vike_errors::ParamValue::error(inner),
                "an Error param, not text"
            );
        }
    }
}

#[test]
fn every_words_variant_renders_back_to_its_old_words() {
    for words in WORDS {
        let w = || words.to_string();
        let leg = vike_marketdata::Symbol::new(words);
        for (refusal, old) in [
            (
                RefusalDeribitOrder::NameNotKept { why: RefusalDeribitName::NotKept { why: w() } },
                format!("deribit: {words}; nothing was sent"),
            ),
            (
                RefusalDeribitOrder::ComboLegSettle { leg, settles: w(), currency: w() },
                format!(
                    "deribit: the combo leg `{leg}` settles in {words} but this account's instrument settles in \
                     {words}: one wallet, one settlement currency, so every leg of a combo settles in it; refused, \
                     nothing sent"
                ),
            ),
            (
                RefusalDeribitOrder::Delivered { name: w() },
                format!(
                    "deribit: {words} was delivered at its expiry (08:00 UTC of the day in its name) and no longer \
                     trades; the order was not sent"
                ),
            ),
            (
                RefusalDeribitOrder::MountedOnly { mounted: w(), symbol: w() },
                format!(
                    "this deribit client signs on its mounted instrument `{words}` only (it cannot sign on \
                     `{words}`: no foreign-instrument source, or its own row could not be read)"
                ),
            ),
            (
                RefusalDeribitOrder::CannotSign {
                    symbol: w(),
                    why: RefusalDeribitForeign::RowUnread { name: w() },
                },
                format!(
                    "cannot sign on `{words}`: the instrument row of `{words}` could not be read from the testnet \
                     (it is not listed, or the venue could not be reached)"
                ),
            ),
            (
                RefusalDeribitOrder::ModifyLookupFailed { words: w() },
                format!("deribit modify could not look the order up by its label: {words}"),
            ),
            (RefusalDeribitOrder::CancelLookupFailed { words: w() }, words.to_string()),
            (RefusalDeribitOrder::CancelLookupRefused { words: w() }, words.to_string()),
            (
                RefusalDeribitOrder::EditRefusedUnread { words: w(), why: w() },
                format!(
                    "{words}; the order could not be re-read ({words}), so it is UNKNOWN \
                     whether it still rests (the next reconcile pass settles it)"
                ),
            ),
            (
                RefusalDeribitOrder::ComboUnmapped { why: ComboMapError::Inactive { id: w() } },
                format!("combo {words} is inactive (no order book)"),
            ),
            (
                RefusalDeribitOrder::ComboUnmapped {
                    why: ComboMapError::LegSymbolMismatch { symbol: w() },
                },
                format!("combo leg symbol mismatch: {words}"),
            ),
        ] {
            renders(&refusal);
            assert_eq!(refusal.to_string(), old);
        }
        for code in INTEGERS {
            for (refusal, old) in [
                (
                    RefusalDeribitOrder::CreateComboFailed { words: w(), code },
                    format!("create_combo failed: {words} ({code})"),
                ),
                (
                    RefusalDeribitOrder::OpeningInsideWindow { name: w(), hours: code },
                    format!(
                        "deribit: {words} is delivered in {code} h and takes no OPENING order inside its last 24 h: \
                         the venue settles a position at the delivery and the engine books no settlement, so it \
                         would hold a position the venue closed. A reduce-only order is still taken; trade a \
                         later expiry"
                    ),
                ),
                (
                    RefusalDeribitOrder::EditRefusedNoWordsUnread { code, why: w() },
                    format!(
                        "deribit refused the edit (code {code}); the order could not be re-read ({words}), so it \
                         is UNKNOWN whether it still rests (the next reconcile pass settles it)"
                    ),
                ),
            ] {
                renders(&refusal);
                assert_eq!(refusal.to_string(), old);
            }
        }
    }
    for code in INTEGERS {
        let refusal = RefusalDeribitOrder::EditRefusedNoWords { code };
        renders(&refusal);
        assert_eq!(refusal.to_string(), format!("deribit refused the edit (code {code})"));
    }
}

#[test]
fn every_figure_variant_renders_back_to_its_old_words() {
    for at in FIGURES {
        let refusal = RefusalDeribitOrder::TrailingActivation { at };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!(
                "deribit's trailing_stop has no activation price; this trailing order states one \
                 ({at}): refused, nothing sent"
            )
        );
        let refusal = RefusalDeribitOrder::DisplayNotPositive { shown: at };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!("deribit needs a positive display quantity, not {at}")
        );
        for tick in FIGURES {
            let refusal = RefusalDeribitOrder::TrailUnderTick { trail: at, tick };
            renders(&refusal);
            assert_eq!(
                refusal.to_string(),
                format!(
                    "deribit: the trail {at} is under the instrument's tick {tick}; refused, nothing sent"
                )
            );
        }
    }
    for (spec, venue) in [(0, 0), (2, 3), (usize::MAX, 1)] {
        let refusal = RefusalDeribitOrder::ComboUnmapped {
            why: ComboMapError::LegCountMismatch { spec, venue },
        };
        renders(&refusal);
        assert_eq!(
            refusal.to_string(),
            format!("combo leg count mismatch: spec {spec}, venue {venue}")
        );
    }
}

/// The unit variants and the venue's ends: the sentences their sites wrote inline.
#[test]
fn every_fixed_variant_renders_back_to_its_old_words() {
    for (refusal, old) in [
        (
            RefusalDeribitOrder::ComboNoDisplay,
            "deribit shows no part of a combo order (no `display_amount` on a combo); refused, \
             never sent at its full size",
        ),
        (
            RefusalDeribitOrder::ComboLimitNoPrice,
            "deribit: a `limit` combo order names no net price; refused, never sent as a combo \
             market order",
        ),
        (RefusalDeribitOrder::TrailNotPositive, "deribit trailing needs a trail above zero"),
        (RefusalDeribitOrder::StopLimitNoPrice, "deribit stop_limit needs a positive limit price"),
        (
            RefusalDeribitOrder::DisplayOnOption,
            "deribit takes no iceberg (`display_amount`) on an option; refused, never sent at its \
             full size",
        ),
        (
            RefusalDeribitOrder::ModifyCombo,
            "deribit modify does not edit a combo order (cancel and re-submit instead)",
        ),
        (
            RefusalDeribitOrder::ModifyKind,
            "deribit modify edits a resting limit, stop or stop_limit order only (a take-profit \
             or a market order is cancelled and re-submitted instead)",
        ),
        (
            RefusalDeribitOrder::ModifyTerms,
            "deribit modify needs a positive finite quantity and price (a stop's trigger)",
        ),
        (
            RefusalDeribitOrder::ModifyNoOrder,
            "the venue holds no order under this order client id, so there is nothing \
             to edit",
        ),
        (
            RefusalDeribitOrder::CancelEmptyLabel,
            "cancel refused: empty order client id (an empty label matches any order)",
        ),
        (
            RefusalDeribitOrder::EditLostUnread,
            "deribit modify: the reply was lost and the order could not be re-read, so it is \
             UNKNOWN whether the edit landed (the next reconcile pass settles it)",
        ),
        (
            RefusalDeribitOrder::EditLostNotApplied,
            "deribit modify: the reply was lost and the order is not at the requested terms (it is \
             untouched or filled), so the edit did not take effect",
        ),
        (
            RefusalDeribitOrder::StopRejectedInGap,
            "reconcile: the stop was rejected during reconnect gap",
        ),
        (
            RefusalDeribitOrder::FiredRejectedInGap,
            "reconcile: the order a stop fired was rejected during reconnect gap",
        ),
        (
            RefusalDeribitOrder::OrderRejectedInGap,
            "reconcile: the order was rejected during reconnect gap",
        ),
        (
            RefusalDeribitOrder::ComboUnmapped { why: ComboMapError::Unparseable },
            "create_combo returned no parseable combo",
        ),
        (
            RefusalDeribitOrder::ComboUnmapped { why: ComboMapError::RatioMismatch },
            "venue combo ratios are not a signed multiple of the spec's",
        ),
        (
            RefusalDeribitOrder::ComboUnmapped { why: ComboMapError::ZeroRatio },
            "combo leg with ratio 0",
        ),
        (
            RefusalDeribitOrder::ComboUnmapped { why: ComboMapError::EmptyLegs },
            "combo with no legs",
        ),
    ] {
        renders(&refusal);
        assert_eq!(refusal.to_string(), old);
    }
}

/// `venue_ended` writes the venue's end of an order it had taken as `map_deribit_order_row` and `ended_by_venue`
/// wrote it before: "no reason given" for an empty `why`.
#[test]
fn a_venue_end_keeps_its_old_words() {
    for words in WORDS {
        let why = if words.is_empty() { "no reason given" } else { words };
        for (end, end_word) in [(EndWord::Cancelled, "cancelled"), (EndWord::Rejected, "rejected")]
        {
            for (whose, whose_words) in [
                (Whose::Order, "the order"),
                (Whose::Stop, "the stop"),
                (Whose::Fired, "the order a stop fired"),
            ] {
                let ended = venue_ended(end, whose, words.to_string());
                renders(&ended);
                assert_eq!(ended.to_string(), format!("deribit {end_word} {whose_words}: {why}"));
            }
        }
    }
}

/// **Each order refusal declares the outcome the catalog id its events carried said** (SPEC_NO_TEXT §5: beside an
/// `error` the id is no longer written, so the error alone says whether the order may be live): one row per pair a
/// producer of this crate writes, its id the one `vike_bridge_core::error_table::outcome_of_refusal_id` reads.
/// Not a row: vike-execution's `RefusalExecutionOrder::OrderKeyNotInTable` (`VenueRest::submit_order`'s and
/// `modify_order`'s key the table did not give), under `order.not_sent` but declared `Refused`: its crate's to change.
#[test]
fn each_order_refusal_declares_the_outcome_its_id_said() {
    use RefusalDeribitOrderId as Id;
    use vike_bridge_core::refusals::RefusalBridgeCoreOrderId as Core;
    use vike_model::RefusalOrderId::{
        ModifyRefused, NotSent, OutcomeUnknown, VenueCapability, VenueRefused,
    };
    let own = [
        // `crate::execution::rest`'s `kind_refusal`, under `submit`
        (Id::KindNotBuilt, VenueCapability),
        (Id::ComboNoDisplay, VenueCapability),
        (Id::ComboLimitNoPrice, VenueCapability),
        (Id::ComboKindNotBuilt, VenueCapability),
        // `venue_named_legs` (a submit's), `VenueRestDeribit::context_for` (a submit's and an edit's)
        (Id::NameNotKept, NotSent),
        (Id::MountedOnly, NotSent),
        (Id::CannotSign, NotSent), // its `why`, a `RefusalDeribitForeign`, is never an event's id
        // `combo_settle_refusal`
        (Id::ComboLegSettle, NotSent),
        // `trigger_refusal`
        (Id::TrailingActivation, VenueCapability),
        (Id::TrailUnderTick, NotSent),
        (Id::TrailNotPositive, NotSent),
        (Id::TriggerNotPositive, NotSent),
        (Id::StopLimitNoPrice, NotSent),
        (Id::TriggerOnOption, VenueCapability),
        // `display_refusal`
        (Id::DisplayNotLimit, VenueCapability),
        (Id::DisplayNotPositive, NotSent),
        (Id::DisplayOnOption, VenueCapability),
        // `VenueRestDeribit::delivery_refusal`
        (Id::OpeningInsideWindow, NotSent),
        (Id::Delivered, NotSent),
        // `VenueRestDeribit::resolve_combo_order`
        (Id::CreateComboFailed, NotSent),
        (Id::ComboUnmapped, NotSent),
        // `VenueRestDeribit::edit_order`
        (Id::ModifyCombo, VenueCapability),
        (Id::ModifyKind, VenueCapability),
        (Id::ModifyTerms, NotSent),
        (Id::ModifyNoOrder, ModifyRefused),
        (Id::ModifyLookupFailed, NotSent),
        (Id::EditRefusedNoWords, VenueRefused),
        (Id::EditRefusedUnread, VenueRefused),
        (Id::EditRefusedNoWordsUnread, VenueRefused),
        // `VenueRestDeribit::settle_edit`
        (Id::EditLostUnread, OutcomeUnknown),
        (Id::EditLostNotApplied, ModifyRefused),
        // `VenueRestDeribit::cancel` through `vike_bridge_core::rest::cancel_rejected_by` (its code's id)
        (Id::CancelEmptyLabel, NotSent),
        (Id::CancelLookupFailed, NotSent),
        (Id::CancelLookupRefused, VenueRefused),
        // `ended_by_venue` (an edit's answer), `crate::execution::event_mapper::map_deribit_order_row`
        (Id::RejectedOrder, VenueRefused),
        (Id::RejectedStop, VenueRefused),
        (Id::RejectedFired, VenueRefused),
        // `crate::execution::resync::map_deribit_history`
        (Id::OrderRejectedInGap, VenueRefused),
        (Id::StopRejectedInGap, VenueRefused),
        (Id::FiredRejectedInGap, VenueRefused),
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    let shared = [
        // `VenueRestDeribit::dispatch_submit`: the venue's answer and a failed call coded by the venue; `edit_order`'s
        // answer in the venue's words (its 11054 `post_only_reject` included)
        (Core::Said, VenueRefused),
        // `VenueRestDeribit::dispatch_submit`: a send that never left (code `0`)
        (Core::Unreached, NotSent),
        // `submit`'s second age check (`vike_bridge_core::exec_actor::too_old_to_post`)
        (Core::TooOldToSend, NotSent),
        // `crate::execution::resync::map_deribit_history`'s ordinary order the venue refused
        (Core::RejectedInGap, VenueRefused),
    ]
    .map(|(id, was)| (id.word(), id.failure_outcome(), was));
    // `crate::execution::spawn_deribit_execution_client`'s `VenueRestRefusing`: its submit and its modify
    let name = RefusalDeribitNameId::NotKept;
    let refusing = [NotSent, VenueCapability].map(|was| (name.word(), name.failure_outcome(), was));
    let rows: Vec<_> = own.into_iter().chain(shared).chain(refusing).collect();
    vike_bridge_core::error_table::assert_outcomes_kept(&rows);
}

/// A combo's reconcile refusal shows the combo's own id through its carrier.
#[test]
fn a_combo_refusal_shows_the_combos_id() {
    let refusal = RefusalDeribitOrder::ComboUnmapped { why: ComboMapError::ZeroRatio };
    assert_eq!(refusal.rendered(), ComboMapError::ZeroRatio.rendered());
}
