//! The declaration's set algebra, and the default that hears every kind, a later one included.

use super::StrategyHears as H;

#[test]
fn the_default_hears_every_kind_and_one_no_version_names_yet() {
    assert_eq!(H::default(), H::ALL);
    let kinds = [
        H::QUOTES,
        H::TRADES,
        H::BOOKS,
        H::MARKS,
        H::REFERENCE_QUOTES,
        H::FLOW,
        H::FILLS,
        H::ORDER_UPDATES,
        H::ORDER_ENDS,
    ];
    for (k, kind) in kinds.iter().enumerate() {
        assert!(H::ALL.any(*kind), "kind {k}");
        assert_eq!(kind.bits().count_ones(), 1, "kind {k} is one bit");
        assert!(kinds.iter().skip(k + 1).all(|other| !kind.any(*other)), "kind {k} is its own bit");
    }
    assert!(H::ALL.any(H::from_bits(1 << 31)), "a later kind is heard by default");
}

#[test]
fn a_set_left_without_a_kind_hears_the_rest() {
    let rule = H::ALL.without(H::TICKS).without(H::ORDER_UPDATES);
    assert!(!rule.any(H::QUOTES) && !rule.any(H::TRADES) && !rule.any(H::BOOKS));
    assert!(!rule.any(H::ORDER_UPDATES));
    assert!(rule.any(H::ORDER_ENDS) && rule.any(H::FILLS) && rule.any(H::MARKS));
    assert!(rule.any(H::TICKS.with(H::FILLS)), "any of several");
    assert_eq!(H::from_bits(rule.bits()), rule, "the bits round-trip");
}
