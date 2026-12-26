use super::*;

/// A row of the `strategy` object (`crate::STRATEGY_FN_NAMES`), not a global name.
fn on_strategy(row: &ReferenceRow) -> bool {
    matches!(
        row.kind,
        ReferenceKind::StrategyVerb | ReferenceKind::StrategyOption | ReferenceKind::StrategyRead
    )
}

/// ⚠ **THE ROWS ARE EXACTLY THE HOST-BOUND NAMES, BOTH DIRECTIONS.**
///
/// A row for a name the host does not bind advertises a call that raises on every bar and self-disables the
/// strategy; a bound name with no row is a verb the user is never told about, on a release install where there is no
/// source tree to read instead. Neither can be caught by reading the table, which is why this iterates
/// `crate::HOST_FN_NAMES`.
///
/// The hooks are skipped: a hook is DEFINED by the script rather than called, so it is not in that roster and should
/// not be ([`the_hook_rows_are_exactly_the_hooks_the_host_calls`] holds them).
#[test]
fn the_rows_are_exactly_the_host_bound_names() {
    let global = |row: &ReferenceRow| row.kind != ReferenceKind::Hook && !on_strategy(row);
    for name in crate::HOST_FN_NAMES {
        let rows = rhai_rows().filter(|(row, _)| global(row) && row.name == *name).count();
        assert_eq!(
            rows, 1,
            "`{name}` is a host-bound function and this table gives it {rows} row(s) — a release install has no \
             source tree, so a name missing here is a verb nobody is told about"
        );
    }
    for (row, _) in rhai_rows().filter(|(row, _)| global(row)) {
        assert!(
            crate::HOST_FN_NAMES.contains(&row.name),
            "`{}` is advertised as callable and the host binds no such name — a script naming it compiles, raises \
             every bar and self-disables",
            row.name
        );
    }
}

/// The same, both ways, for the `strategy` object: one row per `crate::STRATEGY_FN_NAMES` entry, and no Rhai spelling
/// for a name the object does not bind. The rows are `vike_tactics`' (the language is that crate's); their `rhai`
/// spelling is what this host binds, and a row with none is a Rust rule's alone.
#[test]
fn the_strategy_rows_are_exactly_the_objects_names() {
    for name in crate::STRATEGY_FN_NAMES {
        let rows = rhai_rows().filter(|(row, _)| on_strategy(row) && row.name == *name).count();
        assert_eq!(rows, 1, "`strategy.{name}` is bound and this table gives it {rows} row(s)");
    }
    for (row, _) in rhai_rows().filter(|(row, _)| on_strategy(row)) {
        assert!(
            crate::STRATEGY_FN_NAMES.contains(&row.name),
            "`{}` is advertised on the strategy object, which binds no such name",
            row.name
        );
    }
}

/// The same, both ways, for the hooks, matched by CALL FORM (`fn on_bar()` and `fn on_bar(strategy)` are two hooks):
/// one row per `crate::HOOK_FORMS` entry, and no Rhai hook row for a form the host never calls, which a script would
/// define and nothing would run.
#[test]
fn the_hook_rows_are_exactly_the_hooks_the_host_calls() {
    let call = |(name, params): &(&str, &[&str])| format!("fn {name}({})", params.join(", "));
    let hooks = || rhai_rows().filter(|(row, _)| row.kind == ReferenceKind::Hook);
    for form in crate::HOOK_FORMS {
        let c = call(form);
        let rows = hooks().filter(|(row, rhai)| row.name == form.0 && rhai.call == c);
        assert_eq!(rows.count(), 1, "`{c}` is a hook the host calls and needs exactly one row");
    }
    for (row, rhai) in hooks() {
        assert!(
            crate::HOOK_FORMS.iter().any(|form| form.0 == row.name && call(form) == rhai.call),
            "`{}` is advertised as a hook and the host calls no such form",
            rhai.call
        );
    }
}

/// Every Rhai spelling says what it is called, what comes back and what it means; a blank column is a listing that
/// looks complete and answers nothing. Every kind is populated (an empty block would silently vanish), every row of
/// this host has a Rhai spelling and none is the `strategy` object's (those are `vike_tactics`'), and the merged list
/// holds every row of every table once, grouped by kind.
#[test]
fn every_row_carries_a_call_form_a_return_and_a_note() {
    for (row, Spelling { call, returns, note }) in rhai_rows() {
        assert!(call.contains(row.name), "{}'s call form does not name it: {call}", row.name);
        assert!(!returns.is_empty(), "{} says nothing about what it returns", row.name);
        assert!(!note.is_empty(), "{} carries no note", row.name);
    }
    for kind in ReferenceKind::ALL {
        assert!(
            rows().any(|row| row.kind == kind),
            "the {kind:?} block is empty and prints as nothing"
        );
    }
    for row in RHAI_HOST {
        assert!(row.rhai.is_some(), "`{}` is this host's and spelled in no Rhai", row.name);
        assert!(
            !on_strategy(row),
            "`{}` is the strategy object's: its row is vike_tactics'",
            row.name
        );
    }
    let every = RHAI_HOST.len() + TABLES.iter().map(|table| table.len()).sum::<usize>();
    assert_eq!(rows().count(), every, "the merged list drops or repeats a row");
    let kinds: Vec<usize> = rows()
        .map(|row| ReferenceKind::ALL.iter().position(|k| *k == row.kind).unwrap_or(usize::MAX))
        .collect();
    assert!(kinds.is_sorted(), "the merged list is not grouped by kind in print order");
}
