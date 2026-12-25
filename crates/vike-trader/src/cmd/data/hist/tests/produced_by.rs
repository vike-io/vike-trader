//! `--produced-by`: the assertion's own rules, on both routes.

use super::*;

// ---- `--produced-by`: the assertion's own rules, on BOTH routes ----

/// ⚠ **A BLANK `--produced-by` is refused on BOTH routes, in BOTH spellings, with the reason
/// that is actually true of it.**
///
/// It was already refused — as a row in the SELECTOR loop, whose message argues about the
/// store's grouped-series `symbol=` sentinel and tells the operator to *omit the flag to
/// wildcard the dimension*. Both halves are false here: this is not a dimension, and omitting
/// it turns the assertion OFF, which on a sweep is refused outright. So the only guard between
/// a blank prefix and the wire was an untested line that did not know what it was guarding —
/// and lifting `--produced-by` out of that loop, which is what a `rm` refactor does first, was
/// enough to drop it silently.
///
/// The needle is the CONSEQUENCE ("matches every key"), not the flag name, because that is
/// what distinguishes the right refusal from the wrong one that was already passing.
#[test]
fn a_blank_produced_by_is_refused_on_both_routes_with_the_real_reason() {
    for route in [vec![], vec!["--addr", "1.2.3.4:9"]] {
        for blank in ["", "   "] {
            let mut argv = vec![
                "history",
                "rm",
                "--kind",
                "bar",
                "--venue",
                "binance",
                "--produced-by",
                blank,
            ];
            argv.extend(route.iter().copied());
            // ⚠ The argv is refused by the shared reader (`vike_utility::cli` refuses a blank value of
            // EVERY flag, naming it) before `rm`'s own check runs; the reason that is TRUE of a
            // provenance prefix is that check's resolver, and it stays as the second line of
            // defence — so it is held directly, on the same two spellings.
            let err = parse_of(&argv).unwrap_err();
            assert!(err.contains("--produced-by"), "{argv:?}: {err}");
            assert!(!err.is_help(), "{argv:?} is a refusal, not a help page: {err}");
            let own = vike_data::store::store_kind::resolve_produced_by(blank).unwrap_err();
            assert!(own.contains("--produced-by"), "{blank:?}: {own}");
            assert!(
                own.contains("matches every key"),
                "the refusal must give the reason that is TRUE of a provenance prefix, not \
                     the grouped-series sentinel argument it inherited: {own}"
            );
            assert!(
                !own.contains("wildcard the dimension"),
                "…and must not tell the operator to omit the flag, which on a sweep is the \
                     one thing that is refused: {own}"
            );
        }
    }
}

/// **A producer PATH no `STORE_KINDS` row declares is refused at the parse on the LOCAL route too**, in the
/// resolver's own words and before the engine is spawned: the engine would refuse the same spelling with
/// the same sentence, one process later and on the failure rung.
#[test]
fn an_undeclared_producer_path_is_refused_at_the_parse_on_the_local_route() {
    let argv = [
        "history",
        "rm",
        "--kind",
        "bar",
        "--venue",
        "binance",
        "--produced-by",
        "crates/vike-backfill/src/nope.rs",
    ];
    let err = parse_of(&argv).unwrap_err();
    assert!(err.contains("no row in STORE_KINDS declares it"), "{err}");
    assert!(!err.is_help(), "a refusal, not a help page: {err}");
}

/// ⚠ **A PRODUCER PATH is refused on the DATAHUB route and accepted on the LOCAL one, because
/// only one of the two resolves it.**
///
/// `vike_data::store::store_kind::resolve_produced_by` has one caller in the tree —
/// `crates/vike-datahub/src/datahub_cli/store_cmd.rs`'s `run_rm_series`, i.e. the local route.
/// `crates/vike-datahub/src/server/delete.rs`'s `delete_series_verb` calls nothing of the kind, so the
/// same line under `--addr` asserted the PATH as a literal prefix, matched no commit key, and
/// told the operator their store had foreign provenance — a serious-looking finding about the
/// data that was really an unresolved flag.
#[test]
fn a_producer_path_is_refused_on_the_remote_route_and_forwarded_on_the_local_one() {
    let path = "crates/vike-data/src/demo.rs";
    let base = ["history", "rm", "--kind", "bar", "--venue", "binance", "--produced-by", path];

    let err = parse_of(&[&base[..], &["--addr", "1.2.3.4:9"][..]].concat()).unwrap_err();
    assert!(err.contains("PRODUCER PATH"), "{err}");
    assert!(err.contains("--store"), "…and it names the route that DOES resolve one: {err}");

    // The local route forwards it verbatim for the engine to resolve — the behaviour this
    // whole asymmetry exists to preserve rather than to flatten.
    let local = parse_of(&base).expect("a producer path is legitimate on the local route");
    let rm = local.rm.as_ref().expect("rm args");
    assert_eq!(rm.produced_by.as_deref(), Some(path));
    assert!(
        rm_engine_argv(&local, rm).iter().any(|a| a == path),
        "the path reaches the engine unresolved: {:?}",
        rm_engine_argv(&local, rm)
    );
}

/// **`rm` reaches a `source=` lane only when the line names one (`--lane`)**: the name goes to the engine on the local route,
/// and a line without it carries none, so that route's selector stays on the sourceless series. A blank or a globbed
/// lane is refused here, and `--source` on `fetch` is still the fetch axis' roster.
#[test]
fn rm_names_a_lane_to_reach_it_and_a_line_without_one_carries_none() {
    let base = ["history", "rm", "--kind", "quote", "--venue", "dukascopy", "--symbol", "EURUSD"];

    let named = parse_of(&[&base[..], &["--lane", "recorder"][..]].concat()).expect("a lane");
    let rm = named.rm.as_ref().expect("rm args");
    assert_eq!(rm.selector.source.as_deref(), Some("recorder"));
    let argv = rm_engine_argv(&named, rm);
    assert!(argv.windows(2).any(|w| w == ["--source", "recorder"]), "{argv:?}");

    let plain = parse_of(&base).expect("no lane");
    let rm = plain.rm.as_ref().expect("rm args");
    assert_eq!(rm.selector.source, None);
    assert!(!rm_engine_argv(&plain, rm).iter().any(|a| a == "--source"));

    let blank = parse_of(&[&base[..], &["--lane", " "][..]].concat()).unwrap_err();
    assert!(blank.contains("--lane") && blank.contains("non-empty"), "{blank}");
    let glob = parse_of(&[&base[..], &["--lane", "rec*"][..]].concat()).unwrap_err();
    assert!(glob.contains("glob"), "{glob}");

    let fetch = parse_of(&["history", "fetch", "--source", "recorder"]).unwrap_err();
    assert!(!fetch.contains("lane"), "a fetch is not told about lanes: {fetch}");
    let repair = parse_of(&[
        "history", "repair", "--kind", "quote", "--venue", "v", "--symbol", "S", "--source",
        "starter",
    ])
    .unwrap_err();
    assert!(repair.contains("removed by `rm --lane`"), "{repair}");
}

/// A LITERAL prefix is untouched on both routes — the refusals above are narrow, and a prefix
/// carrying no `/` is the ordinary spelling both sides understand.
#[test]
fn a_literal_prefix_reaches_both_routes_unchanged() {
    for route in [vec![], vec!["--addr", "1.2.3.4:9"]] {
        let mut argv = vec![
            "history",
            "rm",
            "--kind",
            "bar",
            "--venue",
            "binance",
            "--produced-by",
            "panel_bars:",
        ];
        argv.extend(route.iter().copied());
        let a = parse_of(&argv).unwrap_or_else(|e| panic!("{argv:?}: {e}"));
        assert_eq!(a.rm.as_ref().and_then(|r| r.produced_by.as_deref()), Some("panel_bars:"));
    }
}

/// A glob in `--produced-by` is refused with the reason that fits a PREFIX: it is matched with
/// `starts_with`, so `pmxt:*` is a literal that matches nothing rather than a pattern.
#[test]
fn a_glob_in_the_prefix_is_refused_as_a_prefix_rather_than_as_a_dimension() {
    let err = parse_of(&[
        "history",
        "rm",
        "--kind",
        "bar",
        "--venue",
        "binance",
        "--produced-by",
        "pmxt:*",
    ])
    .unwrap_err();
    assert!(err.contains("--produced-by") && err.contains("starts_with"), "{err}");
}
