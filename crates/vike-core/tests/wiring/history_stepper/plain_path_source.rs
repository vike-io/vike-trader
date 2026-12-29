//! The plain path folds every phase of the run, read off the folds' source text (it needs nothing of its parent).

/// The body of method `name` in `text` (generic or not): from its `fn` to the line that closes it at the method's indent.
fn method_body<'t>(text: &'t str, name: &str) -> &'t str {
    let start = [format!("fn {name}("), format!("fn {name}<")]
        .iter()
        .find_map(|head| text.find(head.as_str()))
        .unwrap_or_else(|| panic!("no fn {name}"));
    let end = text[start..].find("\n    }\n").unwrap_or_else(|| panic!("fn {name} never closes"));
    &text[start..start + end]
}

/// The value of const `name` in `text`: from its `const {name}:` to the `;` that ends it (its doc is not part of it).
fn const_value<'t>(text: &'t str, name: &str) -> &'t str {
    let start = text.find(&format!("const {name}:")).unwrap_or_else(|| panic!("no const {name}"));
    let end = text[start..].find(';').unwrap_or_else(|| panic!("const {name} never ends"));
    &text[start..start + end]
}

/// The methods `body` calls on `self`, in order (`self.name(` or `self.name::<…>(`, a line break allowed before the
/// dot; a field's own method, `self.bars[id].x(`, is not one).
fn self_calls(body: &str) -> Vec<&str> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    body.match_indices("self")
        .filter_map(|(at, _)| {
            if body[..at].ends_with(word) {
                return None;
            }
            let rest = body[at + "self".len()..].trim_start().strip_prefix('.')?;
            let name = rest.split(|c: char| !word(c)).next()?;
            let after = &rest[name.len()..];
            let after =
                after.strip_prefix("::<").and_then(|r| r.split_once('>')).map_or(after, |(_, r)| r);
            (!name.is_empty() && after.starts_with('(')).then_some(name)
        })
        .collect()
}

/// The words the run's word reads (`run_plan_owes`, `run_core_owes`, `run_shared_owes` and the one mask of owed bits
/// it tests, `RARE_OWED`) for each phase it gates, as a plain path's phase table spells them.
const WORD_INTAKE: &[&str] = &["RARE_INTAKE_WORK"];
const WORD_PLAN: &[&str] = &["plan.at != self.hot.plan_gen", "!plan.plain"];
const WORD_ACCOUNT: &[&str] = &[
    "self.hot.config.margin_call",
    "coin_key()",
    "self.hot.config.max_drawdown",
    "RARE_MOUNT_BUDGET",
];
const WORD_CONDITIONALS: &[&str] = &["RARE_EMULATED_ARMS"];
const WORD_TAIL: &[&str] = &["RARE_MOMENT_TAIL", "RARE_STEP_TAIL"];

/// Asserts that `calls`, what the fold `fold` calls on `self` in order, are `phases`' names, and that each phase is
/// answered on the PLAIN path by its words, somewhere in `side`: the plain fold, its rare rest, the run's word.
fn assert_plain_folds(fold: &str, calls: Vec<&str>, side: &str, phases: &[(&str, &[&str])]) {
    let listed: Vec<&str> = phases.iter().map(|(phase, _)| *phase).collect();
    assert_eq!(
        calls, listed,
        "a phase added to `{fold}` is folded by its plain path or gated in the run's word, then listed in this test"
    );
    for (phase, words) in phases {
        for word in *words {
            assert!(
                side.contains(word),
                "`{fold}`'s phase `{phase}` is answered on the plain path by `{word}` (in the plain fold, its rest or \
                 the run's word), which no longer says it"
            );
        }
    }
}

/// **The plain path folds every phase of the run** (`crates/vike-core/src/runtime/hot/dispatch.rs`): a moment's phases
/// (`fold_moment_one`, `fold_moment`) are the run's (`fold_run_bar`, `fold_run_moment`, each with its `_after_open`
/// half), and each of the run's is answered on the PLAIN path, folded in its own line (`fold_run_plain`,
/// `fold_run_moment_plain`, the step `step_heard_plain`, the rest `run_plain_rest`, `run_moment_plain_rest`) or its gate
/// read by the run's word (`run_owes`); so is each step of a quote's fold (`fold_quote`, its paper books, its hearers and
/// a hearer's step, `crates/vike-core/src/runtime/hot/hooks.rs`) on the tick run's plain path
/// (`fold_quote_plain`, `tick_step_plain`, `quote_plain_rest`, the word `run_quote_owes`). ⚠ A phase added to a moment's
/// fold is added to the run's, and one added to the run's (or to a quote's) is folded by the plain path or gated in the
/// word, then listed here: a step the word calls plain folds no phase but these, so a phase missing from both would be
/// skipped by every plain step of a backtest and by no live bar or quote. The plain steps that follow one another fold
/// as ONE stretch under one guard (`crates/vike-core/src/runtime/cold/history.rs`'s `CoreStepper::run`, decision 0302 amended
/// 2026-12-08): each with its own clock and plain fold, the next joining on the word between plain steps alone, the
/// guard's tail asserted empty after every step.
#[test]
fn the_plain_path_folds_every_phase_of_the_run() {
    let source = |file: &str| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        std::fs::read_to_string(&path).expect("the fold's source")
    };
    let text = source("src/runtime/hot/dispatch.rs");
    let bodies = |text: &str, names: &[&str]| -> String {
        names.iter().map(|name| method_body(text, name)).collect::<Vec<_>>().concat()
    };
    // the run's word, with the one mask of owed bits it tests (`core_thread.rs`'s `RARE_OWED`), whose value names each
    let owed = source("src/runtime/core_thread.rs");
    let owed = const_value(&owed, "RARE_OWED");
    let shared = method_body(&text, "run_shared_owes");
    assert!(shared.contains("RARE_OWED"), "the run's word tests the owed bits as one mask");
    let word = bodies(&text, &["run_plan_owes", "run_core_owes", "run_shared_owes"]) + owed;
    let run_calls = |run: &str, after: &str| {
        [self_calls(method_body(&text, run)), self_calls(method_body(&text, after))].concat()
    };
    let one = self_calls(method_body(&text, "fold_moment_one"));
    assert_eq!(
        one,
        [
            "moment_intake",
            // a bar of an already-closed window: P0's re-close and stale arms, out of line
            "fold_moment_again",
            "moment_fill_at_open",
            "moment_append",
            "close_forming",
            "series_account",
            "moment_mark",
            "moment_account_checks",
            "fire_conditionals_on_bar",
            "moment_steps",
            "moment_tail",
        ],
        "a phase added to `fold_moment_one` is added to the run's fold (`fold_run_bar`), then to its plain path or \
         the run's word (`run_owes`), then listed in this test"
    );
    let moment = run_calls("fold_moment", "fold_moment_after_open");
    assert_eq!(
        moment,
        [
            "rank_moment",
            "moment_intake",
            "close_forming",
            "close_forming",
            "book_bar",
            // P7's width for a bar whose symbol's paper book takes another series' bars (cold)
            "book_width",
            "moment_fill_at_open",
            // P2 to P7, the second half a detail run's rest folds too (`book_moment_plain_rest`)
            "fold_moment_after_open",
            "moment_append",
            "moment_append",
            "close_forming",
            "series_account",
            "moment_mark",
            "moment_account_checks",
            // P5 past the arm bit: a book filed (the bit also counts an arm's route and a spent id), out of line
            "arms_filed",
            // P5 judges each symbol on the bar P1 handed its paper book
            "book_bar",
            "fire_conditionals_on_bar",
            // P6's one strategy equity per account per key, opened afresh (P3 moved the marks)
            "moment_equity_open",
            "moment_steps",
            "moment_tail",
        ],
        "a phase added to `fold_moment` is added to the run's fold (`fold_run_moment`), then to its plain path or \
         the run's word (`run_owes`), then listed in this test"
    );
    // a trade-count bar (decision 0315): the per-bar fold is the one-member moment's phases with the width law asked at
    // its three points, as the run's fold and its plain path ask it in their `COUNT` copies
    let count = self_calls(method_body(&text, "fold_count_bar"));
    assert_eq!(
        count,
        [
            "moment_intake",
            // beside a filed time series of its symbol the count bar is input-only: no P1, no P5 (decision 0307 item 9)
            "book_bar",
            "count_width",
            "moment_fill_at_open",
            "moment_append",
            "close_forming",
            "count_width_again",
            "series_account",
            "moment_mark",
            "count_width_again",
            "moment_account_checks",
            "fire_conditionals_on_bar",
            "moment_steps",
            "count_width_again",
            "book_span",
            "count_tail",
        ],
        "a phase added to `fold_count_bar` is added to the run's fold's `COUNT` copy (`fold_run_bar`), then to its \
         plain path or the run's word, then listed in this test"
    );
    // the plain path writes each point where a phase reads it: the first in its rest (P1 filled), the last where a
    // stretch of plain steps ends (`run_plain_count_closed`, which the run's stretch calls)
    for (fold, names) in [
        ("fold_count_bar", &["fold_count_bar"][..]),
        ("fold_run_bar", &["fold_run_bar", "fold_run_bar_after_open"][..]),
        ("fold_run_plain", &["fold_run_plain", "run_plain_rest", "run_plain_count_closed"][..]),
    ] {
        let got = bodies(&text, names);
        for point in ["CountPoint::Open", "CountPoint::Bar", "CountPoint::Closed"] {
            assert!(got.contains(point), "`{fold}` asks decision 0315's width law at `{point}`");
        }
    }
    let open: &[&str] = &["on_bar_sides_at(", "has_events()", "RARE_MULTI_ACCOUNT"];
    let steps: &[&str] = &["step_heard_plain::<", "hearer.stopped", "RARE_STATUS_TELL"];
    assert_plain_folds(
        "fold_run_bar",
        run_calls("fold_run_bar", "fold_run_bar_after_open"),
        &(bodies(&text, &["fold_run_plain", "run_plain_rest", "run_plain_count_closed"])
            + word.as_str()),
        &[
            // P0 (`moment_intake`'s test in line) with the armed conditional's gate behind its one test, out of line
            ("fold_run_bar_rare", &[WORD_INTAKE, WORD_CONDITIONALS].concat()),
            ("run_count_width", &["CountPoint::Open"]),
            ("run_fill_at_open", open),
            ("fold_run_bar_after_open", &["fold_run_bar_after_open::<COUNT>("]),
            ("run_count_width", &["CountPoint::Bar"]),
            ("run_plan", WORD_PLAN),
            ("debug_check_run_plan", &["debug_check_run_plan("]),
            ("run_mark", &["write_bar_close("]),
            ("run_count_width", &["CountPoint::Closed"]),
            ("moment_account_checks", WORD_ACCOUNT),
            ("fire_conditionals_on_bar", WORD_CONDITIONALS),
            ("run_steps", steps),
            ("run_count_tail", &["CountPoint::Closed", "run_count_tail("]),
            ("moment_tail", WORD_TAIL),
        ],
    );
    assert_plain_folds(
        "fold_run_moment",
        run_calls("fold_run_moment", "fold_run_moment_after_open"),
        &(bodies(
            &text,
            &[
                "fold_run_moment_plain",
                "run_moment_plain_after_open",
                "run_moment_plain_steps",
                "run_moment_plain_rest",
            ],
        ) + word.as_str()),
        &[
            ("moment_intake", WORD_INTAKE),
            // a core of one engine folds its fills at the open in the primary's fill scope, through the scoped twin
            ("run_fill_at_open_scoped", &[open, &["run_fill_at_open_scoped("]].concat()),
            ("run_fill_at_open", open),
            ("fold_run_moment_after_open", &["fold_run_moment_after_open("]),
            ("run_plan", WORD_PLAN),
            ("debug_check_run_plan", &["debug_check_run_plan("]),
            ("run_mark", &["write_bar_close(", "m.marked = true"]),
            ("moment_account_checks", WORD_ACCOUNT),
            ("arms_filed", WORD_CONDITIONALS),
            ("fire_conditionals_on_bar", WORD_CONDITIONALS),
            ("moment_equity_open", &["self.moment_equity_open()"]),
            ("run_steps", &[steps, &["self.run_steps::<true>("]].concat()),
            ("run_moment_tail", WORD_TAIL),
        ],
    );
    // a DETAIL run (a member beside another interval of its symbol): its steps are moments (`fold_moment`'s phases, the
    // rare step the moment door's), each phase answered on its plain path (`fold_book_moment_plain`, its rest, its rows
    // and the loop that asks each step's book) or gated by the word
    let cold = source("src/runtime/cold/history.rs");
    let history = source("src/runtime/hot/history.rs");
    let append: &[&str] = &["series.closed.advance()"];
    assert_plain_folds(
        "fold_moment",
        moment,
        &(bodies(&text, &["fold_book_moment_plain"])
            + bodies(&cold, &["book_moment_plain_rest", "book_moment_bars", "run_books"]).as_str()
            + method_body(&history, "run_book_moments")
            + word.as_str()),
        &[
            ("rank_moment", &["self.rank_run(run)"]),
            ("moment_intake", WORD_INTAKE),
            // P0's re-close and stale arms: a run's source strictly increases, so its bar appends
            ("close_forming", append),
            ("close_forming", append),
            ("book_bar", &["run_book_here(", "plans && clear"]),
            ("book_width", &["self.book_width("]),
            ("moment_fill_at_open", &[open, &["self.run_fill_at_open("]].concat()),
            ("fold_moment_after_open", &["self.fold_moment_after_open("]),
            ("moment_append", append),
            ("moment_append", append),
            ("close_forming", &["series.forming = None"]),
            ("series_account", &[WORD_PLAN, &["self.run_plan("]].concat()),
            ("moment_mark", &["write_bar_close(", "m.marked = true"]),
            ("moment_account_checks", WORD_ACCOUNT),
            ("arms_filed", WORD_CONDITIONALS),
            ("book_bar", WORD_CONDITIONALS),
            ("fire_conditionals_on_bar", WORD_CONDITIONALS),
            ("moment_equity_open", &["self.moment_equity_open()", "forget_moment_equity()"]),
            ("moment_steps", &[steps, &["self.run_steps::<true>("]].concat()),
            ("moment_tail", WORD_TAIL),
        ],
    );
    // the run's STRETCH of plain steps under one guard (decision 0302, amended 2026-12-08): each step of it its own
    // clock and its plain fold, the next joining only on the word between plain steps, and the guard's tail asserted
    // empty (the word zero, no step equity) with the boundary's status check before the next step folds
    let history = source("src/runtime/hot/history.rs");
    for (run, fold, word) in [
        (
            "run_one",
            "core.fold_run_plain::<COUNT, CLOSE>(",
            "!core.run_owes::<CLOSE>(&plan, close)",
        ),
        (
            "run_moments",
            "core.fold_run_moment_plain::<MULTI>(",
            "!core.run_moment_owes(&run, close)",
        ),
    ] {
        let mut rest = method_body(&history, run);
        for said in [
            "self.core.fold_guarded(|core|",
            "loop {",
            "core.stamp_clock_at(close)",
            fold,
            "!core.run_owes_at(at)",
            word,
            "core.hot.step_equity.is_none()",
            "core.debug_assert_status_fresh()",
            "now.store(close, Ordering::Relaxed)",
        ] {
            let at = rest.find(said).unwrap_or_else(|| {
                panic!("`{run}`'s stretch of plain steps no longer says `{said}` after what comes before it")
            });
            rest = &rest[at + said.len()..];
        }
    }
    // a count run's stretch writes the width law's last point where it ends (the plain step leaves its bar's width)
    let ends = method_body(&history, "run_one");
    let end = ends.find("!core.run_owes_at(at)").expect("the stretch's join");
    assert!(
        ends[end..].contains("core.run_plain_count_closed(id)"),
        "a count run's stretch of plain steps writes the width law's last point where it ends"
    );
    // the tick run: a quote's fold, its paper books, the stops it judges, its hearers and one hearer's step
    let hooks = source("src/runtime/hot/hooks.rs");
    let ingest = source("src/runtime/hot/ingest.rs");
    let tick_side = bodies(&text, &["fold_quote_plain", "run_quote_owes", "run_shared_owes"])
        + bodies(&hooks, &["tick_step_plain", "quote_plain_rest"]).as_str()
        + owed;
    let paper: &[&str] = &["on_tick_quote_key(", "has_events()"];
    assert_plain_folds(
        "fold_quote",
        self_calls(method_body(&text, "fold_quote")),
        &tick_side,
        &[
            ("tick_row", &["r.plan != self.hot.plan_gen", "debug_check_tick_row("]),
            ("write_tick_price", &["write_tick_price("]),
            ("fan_out_quote", &["RARE_ADMITTED_FANOUT"]),
            ("quote_paper_books", paper),
            // the stops a quote judges, behind one test of the word (the arm is listed below)
            ("tick_kinds_fire_at_quote", &["RARE_TICK_KINDS"]),
            ("drive_strategy_tick", &["self.drive_strategy_tick::<true, _>("]),
            ("drive_strategy_reference_quote", &["RARE_MOUNT_REF"]),
        ],
    );
    assert_plain_folds(
        "quote_paper_books",
        self_calls(method_body(&ingest, "quote_paper_books")),
        &tick_side,
        &[
            ("engine_mut", paper),
            ("pump_client", &["self.pump_client()"]),
            ("dispatch_applied_fills", &["self.dispatch_applied_fills()"]),
            // the row's books' pump of a core of several engines: the run's word refuses a plain quote there
            ("pump_row_books", &["!self.hot.extra_engines.is_empty()"]),
        ],
    );
    let conditionals = source("src/runtime/cold/conditionals.rs");
    assert_plain_folds(
        "tick_kinds_fire_at_quote",
        self_calls(method_body(&conditionals, "tick_kinds_fire_at_quote")),
        &tick_side,
        &[
            ("fire_paper_conditionals", WORD_CONDITIONALS),
            ("fire_conditionals_at_quote", &["RARE_TICK_CONDITIONALS"]),
        ],
    );
    assert_plain_folds(
        "drive_strategy_tick",
        self_calls(method_body(&hooks, "drive_strategy_tick")),
        &tick_side,
        &[
            ("fire_conditionals_at_quote", &["RARE_TICK_CONDITIONALS"]),
            ("drive_declared_tick", &["RARE_MOUNT_MULTI"]),
            ("step_mount_on_tick", &["tick_step_plain(", "step_mount_on_tick("]),
        ],
    );
    let stopped: &[&str] = &["self.mount_is_stopped("];
    let extras: &[&str] = &["self.step_has_extras(", "RARE_MOUNT_MULTI"];
    assert_plain_folds(
        "step_mount_on_tick",
        self_calls(method_body(&hooks, "step_mount_on_tick_as")),
        &tick_side,
        &[
            ("mount_is_stopped", stopped),
            ("ensure_mount_started", &["!p.started"]),
            ("tell_status_if_due", &["RARE_STATUS_TELL"]),
            ("mount_is_stopped", stopped),
            // a mount deaf to ticks is listed only until it starts (`rebuild_tick_audience`): the word's start check
            ("mount_hears_ticks", &["!p.started"]),
            ("route_of_venue", &["self.hot.extra_engines"]),
            ("ready_mount_broker", &["self.ready_mount_broker("]),
            ("step_has_extras", extras),
            ("lend_step_extras", extras),
            ("end_step_drain", &["self.end_step_drain("]),
        ],
    );
}
