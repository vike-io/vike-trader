//! `backtest trials <id>`'s id: PARSED as a full run id, never judged by its spelling.

use crate::backtest_cli::trials_command::is_full_run_id;

/// **A run id is parsed in the runs' grammar, not judged by its spelling** (the strings audit's §6 D12): `../x-1`
/// and `a/b-1` passed the old `starts_with('@') || !contains('-')` test, and `../x-1` named a directory OUTSIDE the
/// runs root; both are refused now, as a selector and a prefix are, while the two forms a saved run's directory is
/// named by parse.
#[test]
fn a_run_id_is_parsed_in_the_runs_grammar_never_judged_by_its_spelling() {
    for refused in
        ["../outside-1", "a/b-1", "@last", "1756", "1756000000-ab12-0#3", "1756000000-ab-0-9", ""]
    {
        assert!(!is_full_run_id(refused), "{refused:?} is no full run id");
    }
    for id in ["1756000000-ab12-0", "1756000000-4242-3", "job-1756000000-7"] {
        assert!(is_full_run_id(id), "{id:?} is a full run id");
    }
}
