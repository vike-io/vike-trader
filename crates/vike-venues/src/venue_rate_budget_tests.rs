//! The typed budget row writes the strings the untyped row wrote, word for word.

use super::*;

#[test]
fn every_scope_writes_and_reads_its_word() {
    for scope in [BudgetScope::Ip, BudgetScope::Account, BudgetScope::Key, BudgetScope::Connection]
    {
        assert_eq!(serde_json::to_value(scope).unwrap(), scope.as_str());
        assert_eq!(serde_json::from_value::<BudgetScope>(scope.as_str().into()).unwrap(), scope);
    }
}

#[test]
fn a_counter_row_writes_the_bytes_the_string_row_wrote() {
    let row = BudgetCounter {
        venue: Venue::Binance,
        host: "perp".into(),
        scope: BudgetScope::Account,
        class: "order".into(),
        used: 1,
        cap: 2,
        window_ms: 3,
        would_throttle: 4,
    };
    let json = serde_json::to_string(&row).unwrap();
    assert_eq!(
        json,
        r#"{"venue":"binance","host":"perp","scope":"account","class":"order","used":1,"cap":2,"window_ms":3,"would_throttle":4}"#
    );
    assert_eq!(serde_json::from_str::<BudgetCounter>(&json).unwrap(), row);
}
