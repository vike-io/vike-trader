//! A vector run's signals as sides: the four words, and one a bar.

use super::*;

#[test]
fn the_four_signals_are_the_four_cells() {
    let all = [Signal::Long, Signal::Short, Signal::Close, Signal::Hold];
    let sides = sides_of("trend/x.rs", &all, 4).unwrap();
    assert_eq!(sides[..3], [1.0, -1.0, 0.0]);
    assert!(sides[3].is_nan(), "Hold decides nothing");
}

/// One signal a bar: a shorter or a longer answer is refused by name, never padded or cut.
#[test]
fn another_number_of_signals_than_bars_is_refused() {
    for given in [0, 3, 5] {
        let refused = sides_of("trend/x.rs", &vec![Signal::Hold; given], 4).unwrap_err();
        let HarnessError::Validation(refusal) = &refused else {
            panic!("a refusal of the profile, got {refused:?}");
        };
        assert_eq!(refusal.id().word(), "profile.run.engine.vector_signals");
        assert_eq!(
            refusal.to_string(),
            format!(
                "the vector export of \"trend/x.rs\" answered {given} signals for 4 bars: it answers one a bar"
            )
        );
    }
}
