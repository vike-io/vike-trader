//! **The nested walk reaches a code the hub did not declare** (the refusal frame's spec, §5): a tradehub refusal
//! that nests a lower crate's code is checked through the generated columns, since an `Error` param holds a code and
//! not its enum. Two samples, each a tradehub carrier (`tradehub.symbol.facts_refused`, whose `why` carries the
//! error) around a code with a `Text` at a position its variant declares no `vike_errors::Foreign`: a note of a
//! crate below the hubs, and a `RefusalBacktestProfile` code. `vike_errors_table::test_support::assert_nested_foreign`
//! must fail each; the columns' own cases are `src/lib_tests.rs`'s.

use vike_errors::{ErrorCode, ParamValue};
use vike_errors_table::test_support::assert_nested_foreign;
use vike_errors_table::{Framing, entry_of_word, framing};

/// The code of the id `word` over `params`.
fn code(word: &str, params: &[ParamValue]) -> ErrorCode {
    let row = entry_of_word(word)
        .unwrap_or_else(|| panic!("the table lost the id {word}: pick another sample"));
    assert_eq!(row.params.len(), params.len(), "{word}'s params moved: {:?}", row.params);
    assert_eq!(
        framing(row.id),
        Framing::Framed,
        "{word}'s catalog is no longer framed: pick another sample"
    );
    ErrorCode::new(row.id, params).expect("a row's own param count fits a code")
}

/// The tradehub carrier around `inner`.
fn tradehub_sample(inner: ErrorCode) -> ErrorCode {
    let text = ParamValue::text;
    code(
        "tradehub.symbol.facts_refused",
        &[text("engine"), text("BTCUSDT"), ParamValue::error(inner)],
    )
}

/// Whether the nested walk fails `sample`.
fn fails(sample: ErrorCode) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| assert_nested_foreign(&sample)))
        .is_err()
}

#[test]
fn a_nested_note_with_a_text_at_a_typed_position_fails() {
    let note = code("analytics.invalid.equity_zero_on_day", &[ParamValue::text("our words")]);
    assert!(fails(tradehub_sample(note)));
}

#[test]
fn a_nested_backtest_profile_code_with_a_text_fails() {
    let profile =
        code("profile.risk.account_rule_on_simulator", &[ParamValue::text("daily_loss_max")]);
    assert!(fails(tradehub_sample(profile)));
}

/// The same carrier around a typed code passes: the walk fails the `Text`, not the nesting.
#[test]
fn a_nested_code_with_no_text_passes() {
    let typed = code("tradehub.symbol.no_facts_source", &[ParamValue::Uint(1)]);
    assert_nested_foreign(&tradehub_sample(typed));
}
