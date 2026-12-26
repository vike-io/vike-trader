//! The row constructors `REMOVED_ENV` is spelled with, each pinned against the struct literal.

use super::*;

// --- the row constructors `REMOVED_ENV` is spelled with -----------------------------------------
//
// Each pinned against the full struct literal a row spelled before the constructors existed, so a
// constructor that quietly changed a default would change every row built with it and fail here
// first, by name.

#[test]
fn moved_builds_the_literal_of_a_row_whose_value_moved() {
    assert_eq!(
        RemovedSetting::moved(
            "var_x",
            "policy",
            "policy.x",
            ValueMap::PositiveNumber,
            "Phase X",
            "why x",
        ),
        RemovedSetting {
            var: "var_x",
            file: "policy",
            key: Some("policy.x"),
            value: ValueMap::PositiveNumber,
            removed_in: "Phase X",
            why: "why x",
            echo_value: false,
            when_empty: None,
        }
    );
}

#[test]
fn dropped_builds_the_literal_of_a_row_with_nothing_to_paste() {
    assert_eq!(
        RemovedSetting::dropped("var_y", "config", "Phase Y", "why y"),
        RemovedSetting {
            var: "var_y",
            file: "config",
            key: None,
            value: ValueMap::Verbatim,
            removed_in: "Phase Y",
            why: "why y",
            echo_value: false,
            when_empty: None,
        }
    );
}

#[test]
fn echoed_sets_echo_value_and_nothing_else() {
    assert_eq!(
        RemovedSetting::moved("var_x", "f", "k", ValueMap::Switch, "r", "w").echoed(),
        RemovedSetting {
            var: "var_x",
            file: "f",
            key: Some("k"),
            value: ValueMap::Switch,
            removed_in: "r",
            why: "w",
            echo_value: true,
            when_empty: None,
        }
    );
}

#[test]
fn empty_means_sets_when_empty_and_nothing_else() {
    let meaning = EmptyMeaning { meant: "connect DIRECT", write: "direct" };
    let expected = RemovedSetting {
        var: "var_x",
        file: "f",
        key: Some("k"),
        value: ValueMap::Stdin,
        removed_in: "r",
        why: "w",
        echo_value: false,
        when_empty: Some(EmptyMeaning { meant: "connect DIRECT", write: "direct" }),
    };
    assert_eq!(
        RemovedSetting::moved("var_x", "f", "k", ValueMap::Stdin, "r", "w").empty_means(meaning),
        expected
    );
    // The two builders touch disjoint fields, so a row may chain them in either order.
    assert_eq!(
        RemovedSetting::moved("var_x", "f", "k", ValueMap::Stdin, "r", "w")
            .echoed()
            .empty_means(meaning),
        RemovedSetting::moved("var_x", "f", "k", ValueMap::Stdin, "r", "w")
            .empty_means(meaning)
            .echoed(),
    );
    assert_eq!(
        RemovedSetting::dropped("var_z", "", "r", "w").empty_means(meaning),
        RemovedSetting {
            var: "var_z",
            file: "",
            key: None,
            value: ValueMap::Verbatim,
            removed_in: "r",
            why: "w",
            echo_value: false,
            when_empty: Some(EmptyMeaning { meant: "connect DIRECT", write: "direct" }),
        }
    );
}
