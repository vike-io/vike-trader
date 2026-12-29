//! The group layer: a bare group, an unknown, unbuilt or retired verb, and group-level `--help`.

use super::*;

/// The internal short-circuit token `crate::cmd::args::help_requested` carries — control flow, not
/// a diagnostic, so it must never reach a user's terminal. Redeclared here rather than imported
/// (it is `pub(crate)` inside the library): `tests/cli_verbs/help_cli.rs` redeclares the same literal for the
/// same reason.
const HELP_SENTINEL: &str = "help requested";

// -------------------------------------------------------------------------------------------
// The group layer: bare group, unknown verb inside a group, an unbuilt group, a retired word.
// -------------------------------------------------------------------------------------------

/// A bare group (no verb at all) is a usage error naming the group's OWN verb roster — never the
/// generic "unknown group" wording, because the group itself claimed fine; what is missing is a
/// VERB.
///
/// Catches: the "needs a verb" arm collapsing into the "unknown verb" arm (the answer would then be
/// an error line with no `Commands:` table, and the assertion on that table below would fail), and
/// the verb roster going stale (in which case `"submit"` would vanish from it).
#[test]
fn a_bare_group_is_a_usage_error_naming_its_verbs() {
    let out = run(&["trade", "order"], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(Exit::Usage as i32), "stderr: {err}");
    assert!(err.contains("submit"), "the bare-group refusal must name its verbs: {err}");
    assert!(
        err.contains("Usage: vike-trader trade order <COMMAND>"),
        "and print the group's own page: {err}"
    );
    assert!(err.contains("Commands:"), "a bare group is not an unknown one: its page: {err}");
}

/// An unknown verb INSIDE a built group is the mirror case: it names the bad word rather than
/// reporting the group as missing a verb entirely — the two "the group claimed, and then..."
/// failures must stay distinguishable from stderr alone, with no exit-code difference to lean on.
#[test]
fn an_unknown_verb_in_a_built_group_is_a_usage_error_naming_it() {
    let out = run(&["trade", "order", "not-a-real-verb"], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(Exit::Usage as i32), "stderr: {err}");
    assert!(err.contains("unrecognized subcommand"), "must say the verb is unknown: {err}");
    assert!(err.contains("not-a-real-verb"), "must name the offending word: {err}");
    assert!(
        err.contains("For more information, try '--help'."),
        "a bad verb is an error line, not a MISSING one's page: {err}"
    );
}

/// An UNBUILT group (`watch`) is refused BY NAME and says it is designed — never
/// reported as unknown, which is the one distinction an operator who typed it deserves: they read
/// the design table, they did not mistype a word.
#[test]
fn an_unbuilt_group_says_it_is_designed_and_does_not_read_as_unknown() {
    let out = run(&["trade", "watch", "ls"], &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(Exit::Usage as i32), "{err}");
    assert!(err.contains("designed"), "{err}");
    assert!(
        err.contains(
            "`trade watch` is designed but not built yet - every other group `trade --help` \
             names is."
        ),
        "the shared sentence, not an unknown group: an operator who typed `watch` has read the \
         design: {err}"
    );
    assert!(
        err.contains("trade watch"),
        "must name the group itself, not a generic sentence: {err}"
    );
}

/// A retired word is read like any other word that is no group: the old spelling refuses, on the usage
/// rung, and does nothing.
#[test]
fn a_retired_verb_is_no_longer_read() {
    for word in ["doctor", "account-state", "unadmit", "mount-unlatch"] {
        let out = run(&["trade", word, "binance/ALT", "--node", "127.0.0.1:1"], &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(Exit::Usage as i32), "{word}: {err}");
        assert!(err.contains("unknown `trade` group"), "{word}: {err}");
    }
}

/// A RETIRED REPL spelling is refused BY NAME, with the one-shot replacement in the SAME sentence —
/// never a bare "unknown group", which would send an operator who typed a word that shipped for
/// months hunting for a typo that is not there.
#[test]
fn a_repl_word_names_its_one_shot_replacement() {
    for (retired, replacement) in
        [("submit", "trade order submit"), ("positions", "trade position ls")]
    {
        let out = run(&["trade", retired], &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(Exit::Usage as i32), "{retired}: {err}");
        assert!(err.contains(replacement), "{retired}: must name its replacement: {err}");
        assert!(
            err.contains(&format!(
                "`trade {retired}` is a REPL word, not a command. One-shot it is `{replacement}`."
            )),
            "{retired}: a retired word is not an unknown group: {err}"
        );
    }
}

/// A RENAMED leading word (stage 5) is refused by its id on the usage rung, naming the command that
/// replaced it — never an alias, never an unknown group.
#[test]
fn a_renamed_word_names_the_new_spelling() {
    for (was, now) in [
        ("recon", "trade reconcile"),
        ("resume-venue", "trade venue resume"),
        ("market-exit", "trade position close-all"),
        ("panic", "trade position close-all"),
        ("pos", "trade position ls"),
    ] {
        let out = run(&["trade", was, "bybit", "--node", "127.0.0.1:1"], &[]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(Exit::Usage as i32), "{was}: {err}");
        assert!(
            err.contains(&format!(
                "vike-trader trade: error [cli.trade.renamed]: `trade {was}` is now `{now}`: use the \
                 new spelling\n"
            )),
            "{was}: {err}"
        );
        assert!(out.stdout.is_empty(), "{was}: a refusal prints nothing on stdout: {out:?}");
    }
}

// -------------------------------------------------------------------------------------------
// `--help` at GROUP level — the group router's own mechanism
// (`crate::cmd::args::exit_for_parse_error`), never exercised by `tests/cli_verbs/help_cli.rs`'s
// PLANE-level case (see this file's module doc).
// -------------------------------------------------------------------------------------------

/// Each built group's `--help`/`-h` must be a success, on stdout, with no internal token leaked to
/// either stream. Catches the exact historical defect `tests/cli_verbs/help_cli.rs`'s module doc describes
/// for four OTHER commands — the group router routing its own help short-circuit into the error arm
/// instead of `exit_for_parse_error`'s success arm — for the one surface that defect's original
/// sweep never reached, because these groups did not exist yet.
#[test]
fn group_help_is_a_success_on_stdout_and_leaks_no_internal_token() {
    for group in ["order", "position", "strategy"] {
        for flag in ["--help", "-h"] {
            let out = run(&["trade", group, flag], &[]);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "trade {group} {flag}: must exit 0; stderr: {stderr}");
            assert!(
                stdout.to_lowercase().contains("usage:"),
                "trade {group} {flag}: usage must be on stdout: {stdout}"
            );
            assert!(
                !stdout.contains(HELP_SENTINEL) && !stderr.contains(HELP_SENTINEL),
                "trade {group} {flag}: leaked the internal sentinel: stdout={stdout:?} \
                 stderr={stderr:?}"
            );
        }
    }
}
