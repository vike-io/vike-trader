//! The run page's state: who is refused the runs list, what the result tabs ask for beside a summary and
//! when they dial nothing, and the stopped search's flag.

use super::super::*;
use super::support::{seeded_store, state_new};
use crate::backend::backtesthub::saved_run::StudioRunLog;
use crate::panes::results::page::StudioResultTab;
use vike_hub_protocol::access::Role;

/// **A `reader` sees no runs, and the page says so**: the lists draw the role's own refusal in place of rows
/// (the rule is the server's; the window only words it). A role that may list is not refused.
#[test]
fn a_reader_is_refused_the_runs_list_in_words() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.server_role = Some(Role::Reader);
    let why = st.home_runs_refused().expect("a reader is refused the runs list");
    assert!(!why.is_empty());
    st.server_role = Some(Role::Admin);
    assert_eq!(st.home_runs_refused(), None);
}

/// **The log on a server older than the home files is said in words, with no dial**; a run nothing saved
/// has no printed text and no trades to read, and that too dials nothing.
#[test]
fn the_log_of_an_older_server_and_of_an_unsaved_run_dial_nothing() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.server_check = Some(Ok(Vec::new()));
    st.tick_result_extras("1756000000-1-0", StudioResultTab::Log);
    assert_eq!(st.run_page.extras.log, Some(StudioRunLog::OlderServer));
    assert!(!st.run_page_waiting(), "an older server is not asked");

    st.server_check = None;
    for tab in [StudioResultTab::Log, StudioResultTab::Analysis] {
        st.tick_result_extras("", tab);
    }
    assert_eq!(st.run_page.extras.log, Some(StudioRunLog::Nothing));
    assert!(matches!(st.run_page.extras.closed, Some(Err(_))), "no saved copy, no trades");
    assert!(!st.run_page_waiting(), "an unsaved run has nothing to read");
}

/// **The extras belong to one run**: another run on screen drops what was read for the last, and the
/// Performance tab asks for nothing at all.
#[test]
fn another_run_starts_the_extras_again_and_performance_asks_nothing() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.tick_result_extras("", StudioResultTab::Log);
    assert!(st.run_page.extras.log.is_some());
    st.tick_result_extras("1756000000-1-0", StudioResultTab::Performance);
    assert_eq!(st.run_page.extras.run, "1756000000-1-0");
    assert_eq!(st.run_page.extras.log, None, "the last run's log is not this run's");
    assert!(st.run_page.extras.closed.is_none());
    assert!(!st.run_page_waiting(), "Performance draws from the summary alone");
}

/// **A stopped search says so afterwards**: stopping a search from this window sets the flag its setup
/// reads, a stopped plain run does not, and the next search clears it.
#[test]
fn stopping_a_search_is_remembered_until_the_next_one() {
    let (dir, store) = seeded_store();
    let mut st = state_new(&dir, store);
    st.picker.select(0);
    st.start_run();
    st.cancel();
    assert!(!st.run_page.search_stopped, "a stopped backtest is not a stopped search");

    st.grid = vec![StudioParamRow::scanned("fast", "3,5")];
    st.start_sweep();
    st.cancel();
    assert!(st.run_page.search_stopped);
    st.start_sweep();
    assert!(!st.run_page.search_stopped, "a new search starts clean");
}
