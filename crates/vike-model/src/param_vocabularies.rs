//! **This crate's types as an error's params** (decision 0319; the owner's typed param kinds of 2026-12-16):
//! `vike_errors::AsParam` for every type of this crate a refusal names, so `vike_errors::error_enum!` picks a field's
//! kind from its TYPE, the number travels, and the words are written only where the error is rendered.
//!
//! - [`Venue`]: `ParamValue::Venue`, its code; [`AccountRef`]: `Account`, its word; [`MountId`]: `Mount`, its name;
//!   [`OrderClientId`]: `Order`, its text. (The instrument symbol, `vike_marketdata::Symbol`, is told by its type's
//!   name in `vike_errors::param_of::ByDisplay`: the orphan rule keeps its impl out of this crate.)
//! - An enum value: `ParamValue::Enum`, its vocabulary's number and its code there, its position in the type's `ALL`
//!   list, worded by the type's own `Display`. A value no `ALL` holds (`OrderType::Unrecognized`, a venue's word) is
//!   its text.
//!
//! **The vocabulary numbers are [`VOCABULARIES`], ONE list for the workspace, append-only**: a number, and every code
//! in its vocabulary (a position in its type's `ALL`), are never moved or reused, since an older journal holds them;
//! `param_vocabularies_tests.rs` pins every word of every one. [`teach_param_vocabularies`] teaches them all to the
//! process, which a screen's directory (`vike-errors-table`) does before it renders. An enum of a crate ABOVE this one
//! stays `Text`: the screens' directory links this crate and could not word it. So does an enum without a `Display`
//! (`AssetClass`, written `{class:?}`: the text of its `Debug`, which no vocabulary holds) and one whose `ALL` is not
//! append-only (`StoreKindId`, declared in the alphabetical order of its words, so a new kind moves the codes after it).

use std::fmt::Display;

use vike_errors::{AsParam, EnumCode, ParamValue, VENUE_VOCABULARY, Vocabulary};

use crate::accounts::account_keys::AccountRef;
use crate::events::PositionSide;
use crate::{
    AccountTier, ArmingBlock, MountId, OrderClientId, OrderKind, OrderReleasePriceSide,
    OrderStatus, OrderType, ReconcileDivergenceKind, TimeInForce, Venue,
};

/// The venue vocabulary: a code's venue word, its `Display`.
static VENUES: Vocabulary = Vocabulary::new(VENUE_VOCABULARY, |code| {
    Some(Venue::from_code(u8::try_from(code).ok()?)?.to_string())
});

impl AsParam for Venue {
    fn as_param(&self) -> ParamValue {
        VENUES.teach();
        ParamValue::Venue(self.code())
    }
}

impl AsParam for AccountRef {
    fn as_param(&self) -> ParamValue {
        ParamValue::account(&self.word())
    }
}

impl AsParam for MountId {
    fn as_param(&self) -> ParamValue {
        ParamValue::mount(self.name())
    }
}

impl AsParam for OrderClientId {
    fn as_param(&self) -> ParamValue {
        ParamValue::order(self.as_str())
    }
}

/// The values of [`PositionSide`], in code order.
const POSITION_SIDES_ALL: [PositionSide; 3] =
    [PositionSide::Both, PositionSide::Long, PositionSide::Short];

/// The values of [`OrderReleasePriceSide`], in code order.
const RELEASE_SIDES_ALL: [OrderReleasePriceSide; 2] =
    [OrderReleasePriceSide::Above, OrderReleasePriceSide::Below];

/// A value at `code` of the vocabulary `ty`, or the text of `value` when its list holds no such value.
fn enum_param(ty: u16, code: Option<usize>, value: &dyn Display) -> ParamValue {
    match code.and_then(|code| u16::try_from(code).ok()) {
        Some(code) => ParamValue::Enum(EnumCode(ty, code)),
        None => ParamValue::text(&value.to_string()),
    }
}

/// Each closed enum's vocabulary and its `AsParam`: `$all` its values in code order (append-only), their words their
/// `Display`; and [`VOCABULARIES`], every one with the venues'.
macro_rules! param_enums {
    ($($vocabulary:ident = $number:literal: $ty:ty, $all:expr;)+ [$($worded:path),+ $(,)?]) => {
        $(
            static $vocabulary: Vocabulary =
                Vocabulary::new($number, |code| Some($all.get(usize::from(code))?.to_string()));

            impl AsParam for $ty {
                fn as_param(&self) -> ParamValue {
                    $vocabulary.teach();
                    enum_param($number, $all.iter().position(|known| known == self), self)
                }
            }
        )+

        /// Every vocabulary of the workspace (the module doc): the venues' (`vike_errors::VENUE_VOCABULARY`) and one
        /// per closed enum, each number once and never reused.
        pub static VOCABULARIES: &[&Vocabulary] = &[&VENUES, $(&$vocabulary,)+ $(&$worded,)+];
    };
}

param_enums! {
    ORDER_TYPES = 1: OrderType, OrderType::KNOWN;
    TIMES_IN_FORCE = 2: TimeInForce, TimeInForce::ALL;
    ACCOUNT_TIERS = 3: AccountTier, AccountTier::ALL;
    POSITION_SIDES = 4: PositionSide, POSITION_SIDES_ALL;
    RECONCILE_KINDS = 5: ReconcileDivergenceKind, ReconcileDivergenceKind::ALL;
    RELEASE_SIDES = 6: OrderReleasePriceSide, RELEASE_SIDES_ALL;
    ORDER_KINDS = 7: OrderKind, OrderKind::ALL;
    // Worded only, with no `AsParam` here (the refusal frame's PR 1a moves no byte: a field of these types keeps its
    // kind until the PR that types it), then the kit's own two.
    [ARMING_BLOCKS, ORDER_STATUSES, vike_errors::PRODUCERS, vike_errors::DECODE_FAILURES]
}

/// Vocabulary 8: an `ArmingBlock`'s code is its place in `ArmingBlock::ALL` (append-only, bound by the vocabulary's
/// pin), worded by its wire word.
static ARMING_BLOCKS: Vocabulary =
    Vocabulary::new(8, |code| Some(ArmingBlock::ALL.get(usize::from(code))?.word().to_string()));

/// Vocabulary 9: an `OrderStatus`'s code is its place in [`ORDER_STATUSES_ALL`], worded as its wire name.
static ORDER_STATUSES: Vocabulary = Vocabulary::new(9, |code| {
    Some(ORDER_STATUSES_ALL.get(usize::from(code))?.as_str().to_string())
});

/// Every `OrderStatus`, in declaration order: APPEND-ONLY, a code being its place.
const ORDER_STATUSES_ALL: [OrderStatus; 14] = [
    OrderStatus::Initialized,
    OrderStatus::Submitted,
    OrderStatus::Accepted,
    OrderStatus::Triggered,
    OrderStatus::PartiallyFilled,
    OrderStatus::Filled,
    OrderStatus::Canceled,
    OrderStatus::Rejected,
    OrderStatus::Denied,
    OrderStatus::Expired,
    OrderStatus::PendingCancel,
    OrderStatus::Liquidated,
    OrderStatus::Emulated,
    OrderStatus::Released,
];

/// Teach every vocabulary of [`VOCABULARIES`] to this process: what a screen's directory does before it renders a
/// code no producer in this process made.
pub fn teach_param_vocabularies() {
    for vocabulary in VOCABULARIES {
        vocabulary.teach();
    }
}

#[cfg(test)]
#[path = "param_vocabularies_tests.rs"]
mod param_vocabularies_tests;
