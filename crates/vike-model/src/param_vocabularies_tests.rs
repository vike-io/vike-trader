//! `param_vocabularies`: a field of each typed kind travels as that kind and renders back to its text, and every
//! vocabulary's number and words are pinned.

use vike_errors::{EnumCode, ParamValue};
use vike_marketdata::Symbol;

use crate::accounts::account_keys::AccountRef;
use crate::events::PositionSide;
use crate::{
    AccountTier, MountId, OrderClientId, OrderReleasePriceSide, OrderType, ReconcileDivergenceKind,
    TimeInForce, VOCABULARIES, Venue,
};

vike_errors::error_enum! {
    /// One field of each typed kind, under the specs a template writes them with.
    #[derive(Debug)]
    enum TypedFields with ids TypedFieldsId {
        Named { venue: Venue, symbol: Symbol, account: AccountRef, mount: MountId, order: OrderClientId }
            => "model.test.typed_named": "{order:?} of {mount:?} on {account} ({venue} {symbol}, {symbol:?})",
        Coded { order_type: OrderType, tif: TimeInForce, tier: AccountTier, side: PositionSide }
            => "model.test.typed_coded": "a {tier} {side} {order_type} {tif}",
        Kinds { kind: ReconcileDivergenceKind, side: OrderReleasePriceSide }
            => "model.test.typed_kinds": "{kind} at or {side}",
        Unknown { order_type: OrderType } => "model.test.typed_unknown": "{order_type}",
    }
}

/// **A field travels as its TYPE's kind** (`vike_errors::error_enum!`'s `error_code()`, no hand list): a venue as its
/// code, a symbol, an account, a mount and an order client id as their names of their own kinds, an enum value as its
/// vocabulary's number and code, an order type no list holds as its text; and each renders back to the refusal's own
/// text (`checked_error()`, the gate a screen's words rest on).
#[test]
fn a_typed_field_travels_as_its_kind_and_renders_back() {
    let named = TypedFields::Named {
        venue: Venue::Bybit,
        symbol: Symbol::new("BTCUSDT"),
        account: AccountRef::from_word("bybit#DEMO").expect("an account"),
        mount: MountId::new("m-1"),
        order: OrderClientId::new("c-1"),
    };
    assert_eq!(
        named.error_code().params(),
        [
            ParamValue::Venue(Venue::Bybit.code()),
            ParamValue::symbol("BTCUSDT"),
            ParamValue::account("bybit#DEMO"),
            ParamValue::mount("m-1"),
            ParamValue::order("c-1"),
        ]
    );
    assert_eq!(named.checked_error(), Some(named.error_code()), "{named}");

    let coded = TypedFields::Coded {
        order_type: OrderType::StopLimit,
        tif: TimeInForce::PostOnly,
        tier: AccountTier::Demo,
        side: PositionSide::Short,
    };
    assert_eq!(
        coded.error_code().params(),
        [
            ParamValue::Enum(EnumCode(1, 3)),
            ParamValue::Enum(EnumCode(2, 5)),
            ParamValue::Enum(EnumCode(3, 1)),
            ParamValue::Enum(EnumCode(4, 2)),
        ]
    );
    assert_eq!(coded.checked_error(), Some(coded.error_code()), "{coded}");
    let kinds = TypedFields::Kinds {
        kind: ReconcileDivergenceKind::PositionDrift,
        side: OrderReleasePriceSide::Below,
    };
    assert_eq!(kinds.checked_error(), Some(kinds.error_code()), "{kinds}");

    let unknown =
        TypedFields::Unknown { order_type: OrderType::Unrecognized("LIMIT_MAKER".into()) };
    assert_eq!(unknown.error_code().params(), [ParamValue::text("LIMIT_MAKER")]);
    assert_eq!(unknown.checked_error(), Some(unknown.error_code()));
}

/// Every vocabulary's words, by number and code. ⚠ A code may only be ADDED at the end of its list (a new variant
/// appended to its type's `ALL`), never moved, removed or reused: an older journal holds the codes.
const PINNED: &[(u16, &[&str])] = &[
    (
        1,
        &[
            "market",
            "limit",
            "stop",
            "stop_limit",
            "take_profit",
            "market_to_limit",
            "trailing",
            "trailing_limit",
            "pegged",
            "trailing_take_profit",
        ],
    ),
    (2, &["gtc", "ioc", "fok", "gtd", "day", "post-only", "at-open", "at-close"]),
    (3, &["paper", "demo", "live"]),
    (4, &["BOTH", "LONG", "SHORT"]),
    (
        5,
        &[
            "MissingFill",
            "MissingTerminal",
            "OrphanLocalOrder",
            "UnknownOrder",
            "PositionDrift",
            "PositionOnlyExternal",
            "OrphanLocalPosition",
            "BalanceDrift",
            "JournalDivergence",
            "OrderTermsDrift",
        ],
    ),
    (6, &["above", "below"]),
    (
        7,
        &[
            "market",
            "market_close",
            "limit_close",
            "limit",
            "stop",
            "trailing",
            "stop_limit",
            "take_profit",
            "market_to_limit",
            "auction_open",
            "auction_close",
            "trailing_limit",
            "trailing_take_profit",
            "auction_open_to_limit",
        ],
    ),
    (
        8,
        &[
            "none",
            "paper_tier",
            "account_inactive",
            "no_account_row",
            "tier_conflict",
            "no_account_symbol",
            "live_connection_unproven",
            "feature_absent",
            "no_live_arm",
            "no_credentials",
            "exec_flag_unset",
            "live_switch_off",
            "sdk_absent",
            "demo_only_arm",
            "live_only_arm",
            "live_credentials_absent",
            "live_tier_not_wired",
            "no_account_support",
            "account_not_in_store",
            "sidecar_held_elsewhere",
            "preflight_failed",
            "adapter_failed",
            "venue_unreachable",
            "gateway_unavailable",
            "orders_held",
            "feeds_unavailable",
            "fx_market_closed",
            "trade_wire_too_old",
            "no_grid",
            "cash_account_derivative",
        ],
    ),
    (
        9,
        &[
            "INITIALIZED",
            "SUBMITTED",
            "ACCEPTED",
            "TRIGGERED",
            "PARTIALLY_FILLED",
            "FILLED",
            "CANCELED",
            "REJECTED",
            "DENIED",
            "EXPIRED",
            "PENDING_CANCEL",
            "LIQUIDATED",
            "EMULATED",
            "RELEASED",
        ],
    ),
    (10, &["tradehub", "datahub", "gatewayhub", "backtesthub", "strategy builder", "accesshub"]),
    (
        11,
        &[
            "malformed bytes",
            "a value of the wrong shape",
            "bytes cut short",
            "a body that does not decompress",
            "a value that does not encode",
        ],
    ),
];

/// **Each vocabulary number is ONE vocabulary, and its words are pinned** ([`PINNED`]): the venues' at 0 (every roster
/// venue's code reads its word, no other code reads any), then every closed enum's, code by code, and nothing past
/// its last code. Teaching them all makes `vike_errors::word_of` read the same words.
#[test]
fn every_vocabulary_is_one_number_and_its_words_are_pinned() {
    let mut numbers: Vec<u16> = VOCABULARIES.iter().map(|vocabulary| vocabulary.ty()).collect();
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!(numbers.len(), VOCABULARIES.len(), "a vocabulary number is used twice");
    assert_eq!(
        numbers,
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        "a number is never reused; a new one is the next"
    );

    let venues = VOCABULARIES[0];
    assert_eq!(venues.ty(), vike_errors::VENUE_VOCABULARY);
    for code in 0..=u16::from(u8::MAX) + 1 {
        let venue = u8::try_from(code).ok().and_then(Venue::from_code);
        assert_eq!(venues.word(code), venue.map(|venue| venue.word().to_owned()), "venue {code}");
    }
    for (number, words) in PINNED {
        let vocabulary = VOCABULARIES
            .iter()
            .find(|vocabulary| vocabulary.ty() == *number)
            .unwrap_or_else(|| panic!("no vocabulary {number}"));
        let read: Vec<String> = (0u16..).map_while(|code| vocabulary.word(code)).collect();
        assert_eq!(read, *words, "vocabulary {number}: a code is only ever added at the end");
    }

    crate::teach_param_vocabularies();
    assert_eq!(vike_errors::word_of(2, 5).as_deref(), Some("post-only"));
    assert_eq!(vike_errors::word_of(0, 14).as_deref(), Some("hyperliquid"));
}
