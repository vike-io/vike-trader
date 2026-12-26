use super::*;

#[test]
fn parses_role_to_core() {
    let spec = "md:28,core:29,exec:30";
    assert_eq!(core_for_role(spec, Role::MarketData), Some(28));
    assert_eq!(core_for_role(spec, Role::Core), Some(29));
    assert_eq!(core_for_role(spec, Role::Execution), Some(30));
}

#[test]
fn absent_role_is_none() {
    assert_eq!(core_for_role("exec:3", Role::MarketData), None);
    assert_eq!(core_for_role("", Role::Core), None);
}

#[test]
fn tolerates_whitespace_and_case() {
    assert_eq!(core_for_role(" MD : 7 , CORE:8 ", Role::MarketData), Some(7));
    assert_eq!(core_for_role(" MD : 7 , CORE:8 ", Role::Core), Some(8));
}

#[test]
fn bad_value_is_skipped_not_panicked() {
    assert_eq!(core_for_role("md:notanum,core:5", Role::MarketData), None);
    assert_eq!(core_for_role("md:notanum,core:5", Role::Core), Some(5));
}

#[test]
fn last_matching_key_wins_is_irrelevant_first_wins() {
    // `find` returns the first match — a deterministic, documented rule.
    assert_eq!(core_for_role("core:1,core:2", Role::Core), Some(1));
}
