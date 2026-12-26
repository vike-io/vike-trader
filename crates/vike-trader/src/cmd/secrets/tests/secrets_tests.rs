use std::assert_matches;
use vike_secrets::CredentialSource;

use super::list_path::{Presence, describe, presence};
use super::*;

fn parse_of(args: &[&str]) -> Result<Args, args::Stop> {
    parse(args.iter().map(|s| s.to_string()))
}

/// The `account` plane's parser, over the same [`Args`].
fn account_of(args: &[&str]) -> Result<Args, args::Stop> {
    parse_account(args.iter().map(|s| s.to_string()))
}

/// [`unrecorded_line`] is the sentence three writers' reporters each printed with their own
/// `eprintln!` (`report_unrecorded_account`, `set.rs`'s `report_unrecorded`,
/// `crate::cmd::backend::report_unrecorded_hub_keys`): each one's bytes, whole, from the arguments
/// each now passes.
#[test]
fn every_journal_miss_reads_as_its_writer_printed_it() {
    let e = vike_secrets::ChangeAppendError {
        dir: std::path::PathBuf::from("/p/settings/state/changes"),
        source: vike_change_journal::ChangeJournalError::Serialize("boom".to_string()),
    };
    let cause = e.source.to_string();
    assert_eq!(
        unrecorded_line("vike-trader backend: ⚠ the keys were saved", "the write", &e),
        format!(
            "vike-trader backend: ⚠ the keys were saved, but the change journal in \
             /p/settings/state/changes could not record the write: {cause}"
        )
    );
    assert_eq!(
        unrecorded_line("vike-trader account: ⚠ account 7 was written", "it", &e),
        format!(
            "vike-trader account: ⚠ account 7 was written, but the change journal in \
             /p/settings/state/changes could not record it: {cause}"
        )
    );
}

#[test]
fn each_subcommand_parses() {
    assert_eq!(parse_of(&["ls"]).unwrap().sub, Sub::List);
    assert_eq!(parse_of(&["path"]).unwrap().sub, Sub::Path);
    assert_eq!(account_of(&["ls"]).unwrap().sub, Sub::Accounts);
    let rm = account_of(&["rm", "--id", "7", "--confirm", "7"]).unwrap();
    assert_eq!((rm.sub, rm.account_action.as_deref()), (Sub::Account, Some("rm")));
}

/// `--file` is GONE with the credential FILE store (2026-10-07), and is refused BY NAME on every
/// subcommand — in both flag forms — rather than read as an unknown option, so a script that still
/// passes it is told what replaced it. `template` likewise.
#[test]
fn the_removed_file_flag_and_template_verb_are_refused_by_name() {
    for args in [
        &["ls", "--file", "/tmp/a.env"][..],
        &["path", "--file=/tmp/b.env"][..],
        &["set", "K", "--file", "x"][..],
    ] {
        let err = parse_of(args).unwrap_err();
        assert!(err.contains("--file was removed"), "{args:?}: {err}");
        assert!(err.contains("VIKE_SETTINGS_DIR"), "{args:?}: it names the replacement: {err}");
    }
    let err = parse_of(&["template"]).unwrap_err();
    assert!(err.contains("`secrets template` was removed"), "{err}");
    assert!(err.contains("secrets init"), "{err}");
}

#[test]
fn defaults_are_none_so_the_runner_resolves_them() {
    assert_eq!(
        parse_of(&["ls"]).unwrap(),
        Args {
            sub: Sub::List,
            venue: None,
            json: false,
            key: None,
            from_env: None,
            dry_run: false,
            account_id: None,
            account: None,
            venue_account_id: None,
            replace: false,
            clear: false,
            from_id: None,
            to_id: None,
            account_action: None,
            account_symbol: None,
            account_fact: None,
            account_fact_value: None,
            tier: None,
            max_exposure: None,
            leverage: None,
            margin_mode: None,
            label: None,
            no_label: false,
            confirm: None,
            from_settings_dir: None,
            only: None,
            root: None,
            gateway_version: None,
            java_path: None,
            check: false,
        }
    );
}

#[test]
fn usage_errors_are_clean() {
    let bare = parse_of(&[]).unwrap_err();
    assert!(!bare.is_help(), "a bare `secrets` is a usage error: {bare}");
    // ⚠ NO token is named back, a mistyped sub-verb included: this plane is read with its values
    // hidden, because on `set` the likeliest unrecognised token is the secret.
    let typo = parse_of(&["frobnicate"]).unwrap_err();
    assert!(!typo.is_help() && !typo.contains("frobnicate"), "{typo}");
    assert!(parse_of(&["ls", "--nope"]).unwrap_err().contains("--nope"));
}

#[test]
fn help_short_circuits_at_both_levels() {
    assert!(parse_of(&["--help"]).unwrap_err().is_help());
    assert!(parse_of(&["ls", "-h"]).unwrap_err().is_help());
    assert!(account_of(&["--help"]).unwrap_err().is_help());
    assert!(account_of(&["add", "-h"]).unwrap_err().is_help());
}

/// **The store is the settings DATABASE inside the dispatcher's settings directory**, and nothing
/// resolves a second one: with no directory the walk from the working directory answers.
#[test]
fn the_store_is_the_database_inside_the_dispatchers_settings_dir() {
    let settings = Path::new("/opt/vike/settings");
    assert_eq!(settings_dir_of(Some(settings), None), settings);
    assert_eq!(
        vike_secrets::db_path_in(&settings_dir_of(Some(settings), None)),
        settings.join("db").join("vike.db")
    );
    assert_eq!(settings_dir_of(None, None), vike_secrets::workspace_settings_dir_from(None));
}

/// **Given a `None` directory beside a `Some` override, [`settings_dir_of`] resolves the NAMED
/// directory — and this is the test that would go red the day somebody spells the blind resolver
/// here again.**
///
/// The claim it refutes is a reasonable-sounding one: *the last arm of [`settings_dir_of`] runs
/// only when the dispatcher's boot found nothing, and in that case the override-blind walk is the
/// same pure resolver under the same `None`, so it cannot answer differently.* It cannot — the two
/// resolvers genuinely diverge on that input, which is what this pins.
///
/// What the defect COST, when the pairing was reachable: on such a box every daemon read the
/// named store (the whole-map loader of the day resolved it through
/// `workspace_settings_dir_from`, the override carried the whole way), while `vike-trader secrets
/// path` printed the relative last resort. That is the one answer this command may not get wrong
/// — the operator running it is already looking for a misconfiguration, and it would point them at
/// a store nothing on the box reads.
///
/// ⚠ **`crate::run` can no longer PRODUCE this pairing**, because `vike_boot::boot` honours a
/// name with no walk (`vike_secrets::project_settings_dir_for`). The inputs here are therefore
/// synthetic ON PURPOSE: this is a unit test of [`settings_dir_of`]'s own contract, so it keeps
/// covering the fallback arm whether or not any caller can reach it, and it is deliberately not
/// deleted along with the reachability —
/// `a_boot_with_no_working_directory_resolves_the_named_directory` is the pin on the upstream
/// half, and if that one regresses this one is what still holds the behaviour.
///
/// The `assert_ne!` is deliberate and load-bearing: the two `assert_eq!`s above it pass under
/// the blind spelling too whenever the CHECKOUT the test runs in happens to walk to a matching
/// path, and only the inequality states the property that actually broke.
#[test]
fn the_store_honours_the_override_when_no_settings_dir_was_resolved() {
    let named = "/srv/vike-<unit>/settings";

    // What every OTHER credential reader on that box resolves, override in hand.
    let daemon_reads = vike_secrets::workspace_settings_dir_from(Some(named));
    assert_eq!(daemon_reads, Path::new(named));

    assert_eq!(
        settings_dir_of(None, Some(named)),
        daemon_reads,
        "`secrets path` must name the store the rest of the program opens"
    );
    assert_ne!(
        vike_secrets::workspace_settings_dir_from(None),
        daemon_reads,
        "the override-BLIND spelling cannot produce the named store — that is the defect"
    );

    // …and a settings directory that WAS resolved is still what answers: the override rung is a
    // fallback, never a second opinion about a directory the boot already named.
    let settings = Path::new("/opt/vike/settings");
    assert_eq!(settings_dir_of(Some(settings), Some(named)), settings);
}

/// **The reachability half — and the direction it measures has FLIPPED, which is the finding.**
///
/// It used to assert that this dispatcher really does hand [`settings_dir_of`] a `None` directory
/// beside a `Some` override, because `vike_boot::boot` resolved the directory as
/// `spec.cwd.and_then(..)` and so dropped a name that needed no walk. #1514 taught this command
/// to survive that pairing; the ROOT CAUSE is now fixed in `vike_boot::boot`, which calls
/// `vike_secrets::project_settings_dir_for` — so the pairing no longer exists and the FIRST
/// assertion below is the one that would go red if it came back.
///
/// The test is kept rather than deleted precisely because of that: it is the pin on the upstream
/// behaviour this command's fallback rung was written for, and a regression there is silent —
/// every daemon on the box keeps reading the named store while `secrets path` starts printing a
/// relative last resort, with nothing failing anywhere. [`settings_dir_of`]'s own unit test
/// (`the_store_honours_the_override_when_no_settings_dir_was_resolved`) still drives the
/// synthetic pairing directly, so the fallback stays covered whether or not a boot can produce
/// it.
///
/// It runs the REAL `vike_boot::boot` under the same spec `crate::resolve_policy` builds, with
/// the input that used to produce the pairing: no working directory. `cwd` is a `BootSpec`
/// FIELD, so this needs no process-global mutation and races nothing — the same reason
/// `vike_secrets::project_settings_dir_for` takes it as a parameter one layer down.
///
/// ⚠ `settings: SettingsLoad::Load` mirrors `crate::resolve_policy` rather than skipping: the
/// claim is about the sequence this binary actually runs. The named directory below does not
/// exist, so the loader opens nothing, and `env` is this test's own map — nothing here reads the
/// real environment or the real settings tree.
#[test]
fn a_boot_with_no_working_directory_resolves_the_named_directory() {
    let named = "/srv/vike-<unit>/settings";
    let env: std::collections::HashMap<String, String> =
        [("VIKE_SETTINGS_DIR".to_string(), named.to_string())].into_iter().collect();

    let booted = vike_boot::boot(&vike_boot::BootSpec {
        fence: vike_boot::Fence::None("a unit test closes no fence over the test process"),
        env: &env,
        cwd: None,
        identity: vike_boot::Identity { name: "vike-trader", version: "0.0.0-test" },
        removed_env: vike_boot::RemovedEnv::Refuse,
        settings: vike_boot::SettingsLoad::Load,
        credentials: vike_boot::Credentials::Deferred("this test opens no credential store"),
        log_home: vike_boot::LogHome::UnderSettings,
        disclosure: vike_boot::Disclosure::Skip("no disclosure is rendered here"),
    })
    .expect("a boot with no working directory is a legitimate boot, not a failure");

    assert_eq!(
        booted.settings_dir.as_deref(),
        Some(Path::new(named)),
        "a NAMED settings directory needs no walk — dropping it because the working directory \
             is gone is the defect this asserts against"
    );
    assert_eq!(
        booted.settings_dir_override.as_deref(),
        Some(named),
        "…and the rung that answered is still reported"
    );

    assert_eq!(
        settings_dir_of(booted.settings_dir.as_deref(), booted.settings_dir_override.as_deref()),
        Path::new(named),
        "end to end: the dispatcher's own values must resolve the NAMED store — now through \
             the FIRST arm, where they used to reach the fallback"
    );
}

/// Every `CredentialSource` variant must be distinguishable in the output, and none may carry a value.
#[test]
fn describe_names_the_store_and_never_a_secret() {
    let found = describe(&CredentialSource::Database(PathBuf::from("/p/settings/db/vike.db")));
    assert!(found.contains("/p/settings/db/vike.db"));
    assert!(describe(&CredentialSource::None).contains("no account is running"));
    assert_ne!(found, describe(&CredentialSource::None));
    assert!(!found.contains('='), "a store description must never carry a KEY=value: {found}");
}

/// **Only `NotFound` is absence; a probe that FAILED is its own answer.**
///
/// This is the guard, and it is the whole point of [`Presence`]. The old probe was
/// `Path::exists`, which folds EVERY error into `false` — so an unsearchable project root
/// (`EACCES`) reported the store as cleanly absent and `path` printed the fresh-install advice
/// for a permissions bug. The `exists()` assertion below is that defect, reproduced: it is what
/// this command used to print from, and it still answers `false` here.
///
/// ⚠ The third state is produced by probing THROUGH a regular file (`ENOTDIR`) rather than by
/// `chmod 0o000` on a parent — a mode-based denial is a no-op for root, and CI runs as root, so
/// that shape would pass VACUOUSLY there. `ENOTDIR` is uid-independent. Unix-only: Windows reports a path under a file as
/// `ERROR_PATH_NOT_FOUND`, which IS `NotFound`, so there is no non-`NotFound` error to make
/// portably — the two states above are still checked there.
///
/// ⚠ **The fixture is a BOUND `tempfile::TempDir`, and all three reasons are load-bearing.**
/// It used to mint `<system-temp>/vike-trader-presence-<pid>-<ThreadId>` directly in the shared
/// system temp root, and that shape failed this test's own contract three ways at once. (1) Its
/// FIRST assertion needs the store to be ABSENT, so any leftover of that name decides the
/// verdict from outside the fixture — and Linux recycles pids while nextest runs one test per
/// process, so the name is not as unique across users as it looks. (2) `/tmp` is 1777 sticky:
/// a leftover owned by the OTHER user makes the leading `remove_dir_all` fail `EACCES`, which
/// `let _ =` swallowed, after which `create_dir_all` returns **Ok** (std treats `EEXIST` on a
/// directory as success) and the test asserts about a stranger's directory. (3) Its only
/// cleanup was the LAST STATEMENT, so any earlier panic leaked the directory permanently —
/// which is the state that arms (1) and (2) for the next user. A `TempDir` claims its name
/// `O_EXCL` and removes it on the panic path too, so none of the three survives.
#[test]
fn only_not_found_reads_as_absent_and_a_failed_probe_says_so() {
    let dir = tempfile::tempdir().expect("tempdir");
    let d = dir.path().to_path_buf();
    let store = d.join("vike.db");

    let p = presence(&store);
    assert_matches!(p, Presence::Absent, "nothing there: NotFound IS established absence");
    assert_eq!(p.label(), "absent");

    std::fs::write(&store, "ACME_LIVE_API_KEY=never-printed\n").unwrap();
    let p = presence(&store);
    assert_matches!(p, Presence::Present, "a file that stats is present");
    assert_eq!(p.label(), "present");

    #[cfg(unix)]
    {
        let under_a_file = store.join("db").join("vike.db");
        assert!(
            !under_a_file.exists(),
            "the OLD probe answers `false` here — that is the defect, not the fixture"
        );
        let p = presence(&under_a_file);
        assert_matches!(p, Presence::Undetermined(_), "ENOTDIR is not absence: {p:?}");
        let label = p.label();
        assert!(label.contains("could not be determined"), "{label}");
        assert!(!label.contains("absent"), "a failed probe must not read as absence: {label}");
    }

    // **THE POSITIVE PROOF that the fixture is OWNED**, and the reason this is a `drop` rather
    // than the `remove_dir_all` that stood here. A green run cannot tell an owned directory
    // from a leaked one — the old inline cleanup ran on the PASSING path too, and every
    // directory it leaked was left by a run that panicked first. Dropping the handle and
    // finding the tree gone is the property itself, and it holds on the panic path by
    // construction because `Drop` is what runs there.
    drop(dir);
    assert!(
        !d.exists(),
        "the fixture must remove itself: {} survived its own TempDir, and a leftover here is \
             exactly what decides this test's FIRST assertion from outside the fixture for the \
             next user on a 1777 sticky /tmp",
        d.display()
    );
}

#[test]
fn usage_documents_every_subcommand_and_where_the_store_is() {
    let usage = args::help_tree(&super::grammar::command());
    for needle in [
        "ls",
        "path",
        "set",
        "rm",
        "init",
        "--dry-run",
        "settings/rows/settings.db",
        "settings/db/keys.db",
        "VIKE_SETTINGS_DIR",
    ] {
        assert!(usage.contains(needle), "the help must mention {needle}");
    }
}

// --- the help and the missing-subcommand error name every subcommand `parse` accepts ----------------
//
// A subcommand was once accepted by `parse`, shipped in the CHANGELOG, and absent from
// `vike-trader secrets --help` — which is where an operator looking for it looks, and what a probe of
// "does this box's binary have the verb" reads. The sub-verb ROSTER is `clap`'s own now (the
// `SubCommand` enum), so what can still drift is the PROSE half of the help, `LONG_ABOUT`, which lists
// each verb by hand: that is what is held to the roster here, in both directions.

/// Every subcommand word `parse` accepts: the visible subcommands of the `clap` command.
fn accepted_subcommands() -> Vec<String> {
    visible_subcommands(&super::grammar::command())
}

/// Every subcommand word `parse_account` accepts.
fn accepted_account_subcommands() -> Vec<String> {
    visible_subcommands(&super::grammar::account_command())
}

fn visible_subcommands(cmd: &clap::Command) -> Vec<String> {
    cmd.get_subcommands().filter(|c| !c.is_hide_set()).map(|c| c.get_name().to_string()).collect()
}

/// The subcommand words a prose text lists: the first token of each line in its `subcommands:`
/// section that is indented by exactly two spaces (a description line is indented further), and
/// every token after a lone `|` on such a line (`add | rename | …`).
fn listed_subcommands(prose: &str) -> Vec<&str> {
    prose
        .split("subcommands:\n")
        .nth(1)
        .expect("the prose has a `subcommands:` section")
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("  ")?;
            if rest.starts_with(' ') {
                return None;
            }
            let tokens: Vec<&str> = rest.split_whitespace().collect();
            let mut words = vec![*tokens.first()?];
            words.extend(tokens.windows(2).filter(|w| w[0] == "|").map(|w| w[1]));
            Some(words)
        })
        .flatten()
        .collect()
}

/// The accepted subcommands a prose text does not list.
fn missing_from(prose: &str, accepted: &[String]) -> Vec<String> {
    let listed = listed_subcommands(prose);
    accepted.iter().filter(|word| !listed.contains(&word.as_str())).cloned().collect()
}

/// **`--help` lists every subcommand `parse` accepts — and nothing `parse` would refuse.** Both
/// directions, so the roster can neither lose a verb silently nor keep naming one that is gone.
#[test]
fn usage_lists_every_subcommand_parse_accepts_and_no_other() {
    for (plane, accepted, prose, anchors) in [
        ("secrets", accepted_subcommands(), LONG_ABOUT, ["ls", "copy-hub-keys"]),
        ("account", accepted_account_subcommands(), ACCOUNT_LONG_ABOUT, ["ls", "copy-credentials"]),
    ] {
        // The derivation must have read the real command, or every assertion below is about nothing.
        assert!(
            anchors.iter().all(|anchor| accepted.iter().any(|w| w == anchor)),
            "derived {accepted:?} from the `clap` command"
        );
        assert_eq!(
            missing_from(prose, &accepted),
            Vec::<String>::new(),
            "`vike-trader {plane} --help` does not list a subcommand its parser accepts"
        );
        for word in listed_subcommands(prose) {
            assert!(
                accepted.iter().any(|a| a == word),
                "`vike-trader {plane} --help` lists `{word}`, which its parser does not accept"
            );
        }
    }
}

/// The negative control for the test above: with the `copy-hub-keys` entry cut out of a copy of
/// the prose, the very same check names it. Without this an empty result could be a derivation that
/// stopped looking, which is the shape of pass this repository calls an assertion that cannot fail
/// for its stated reason.
#[test]
fn the_usage_check_names_a_subcommand_that_is_cut() {
    let accepted = accepted_subcommands();
    let doctored = LONG_ABOUT.replacen("\n  copy-hub-keys\n", "\n", 1);
    assert_ne!(doctored, LONG_ABOUT, "the mutation must remove the entry, or it proves nothing");
    assert_eq!(missing_from(&doctored, &accepted), ["copy-hub-keys"]);
}

/// The missing-subcommand refusal enumerates the same roster as `parse` — `clap` derives it from the
/// enum, so this is what keeps a future hand copy from drifting.
#[test]
fn the_missing_subcommand_error_lists_the_same_roster() {
    let err = parse_of(&[]).unwrap_err();
    assert!(!err.is_help(), "a bare `secrets` is a usage error: {err}");
    for word in accepted_subcommands() {
        assert!(err.contains(&word), "the refusal does not name `{word}`: {err}");
    }
    let err = account_of(&[]).unwrap_err();
    assert!(!err.is_help(), "a bare `account` is a usage error: {err}");
    for word in accepted_account_subcommands() {
        assert!(err.contains(&word), "the refusal does not name `{word}`: {err}");
    }
}

// --- copy-hub-keys: grammar and the PURE decision (end-to-end: crates/vike-trader/tests/cli_verbs/secrets_cli/copy_hub_keys.rs) ---

mod copy_hub_keys_cases {
    use std::collections::{BTreeMap, HashMap};

    use vike_venues::credential_keys::{PLATFORM_KEYS, RETIRED_HUB_KEYS, platform_key_service};

    use super::super::copy_hub_keys::{Fate, differs_refusal, plan, same_store, selected_names};
    use super::*;
    #[test]
    fn the_verb_parses_with_its_flags_and_needs_a_source() {
        let a = parse_of(&["copy-hub-keys", "--from-settings-dir", "/srv/a/settings"]).unwrap();
        assert_eq!(a.sub, Sub::CopyHubKeys);
        assert_eq!(a.from_settings_dir.as_deref(), Some("/srv/a/settings"));
        assert!(!a.dry_run && !a.replace && a.only.is_none());

        let a = parse_of(&[
            "copy-hub-keys",
            "--from-settings-dir=/srv/a/settings",
            "--only",
            "datahub",
            "--dry-run",
            "--replace",
        ])
        .unwrap();
        assert!(a.dry_run && a.replace);
        assert_eq!(a.only.as_deref(), Some("datahub"));

        // The source is never defaulted, and an empty one is not a source.
        let err = parse_of(&["copy-hub-keys"]).unwrap_err();
        assert!(err.contains("--from-settings-dir DIR"), "{err}");
        // A blank value is refused for EVERY flag by the shared reader, in its own words.
        let err = parse_of(&["copy-hub-keys", "--from-settings-dir", " "]).unwrap_err();
        assert!(err.contains("--from-settings-dir"), "{err}");
    }

    /// **No VALUE has a way onto this verb's command line**: there is no value flag, and a positional
    /// is an unknown option like on every verb but `set`/`account`.
    #[test]
    fn the_verb_takes_no_positional_and_no_value() {
        let err =
            parse_of(&["copy-hub-keys", "--from-settings-dir", "/a", "deadbeef"]).unwrap_err();
        assert!(err.contains("unknown option"), "{err}");
        assert!(
            parse_of(&["copy-hub-keys", "--from-settings-dir", "/a", "--from-env", "X"]).is_err()
        );
    }

    /// Its flags are refused off it, and `--replace` / `--dry-run` are still refused where they mean
    /// nothing — the rule every flag on this command obeys.
    #[test]
    fn its_flags_are_refused_on_other_verbs() {
        assert!(
            parse_of(&["ls", "--from-settings-dir", "/a"]).unwrap_err().contains("copy-hub-keys")
        );
        assert!(parse_of(&["ls", "--only", "datahub"]).unwrap_err().contains("copy-hub-keys"));
        assert!(parse_of(&["set", "K", "--replace"]).is_err());
        assert!(parse_of(&["ls", "--dry-run"]).is_err());
    }

    /// The live table narrowed by service: the names decision 0288 retired (`RETIRED_HUB_KEYS`) are never
    /// selected, and `--only tradehub` (a service left with no key of its own) is refused by name.
    #[test]
    fn selected_names_are_the_live_platform_table_narrowed_by_service() {
        let live: Vec<&str> =
            PLATFORM_KEYS.into_iter().filter(|k| !RETIRED_HUB_KEYS.contains(k)).collect();
        assert_eq!(selected_names(None).unwrap(), live);
        let dh = selected_names(Some("datahub")).unwrap();
        assert!(
            !dh.is_empty() && dh.iter().all(|k| platform_key_service(k) == Some("vike-datahub"))
        );
        let gh = selected_names(Some("gatewayhub")).unwrap();
        assert!(
            !gh.is_empty() && gh.iter().all(|k| platform_key_service(k) == Some("vike-gatewayhub"))
        );
        assert_eq!(dh.len() + gh.len(), live.len(), "two services partition it");
        let tradehub = selected_names(Some("tradehub")).unwrap_err();
        assert!(tradehub.contains("decision 0288") && tradehub.contains("--only gatewayhub"));
        let refusal = selected_names(Some("everything")).unwrap_err();
        assert!(
            refusal.contains("datahub") && refusal.contains("gatewayhub"),
            "the refusal names every service the flag takes: {refusal}"
        );
    }

    /// **The decision, every arm**: absent in the source, added, identical (after the trim the servers
    /// apply), and DIFFERS.
    #[test]
    fn the_plan_decides_each_name() {
        let names = selected_names(None).unwrap();
        let mut source = BTreeMap::new();
        source.insert(names[0].to_string(), "aaa".to_string());
        source.insert(names[1].to_string(), "bbb".to_string());
        source.insert(names[2].to_string(), "ccc".to_string());
        source.insert(names[3].to_string(), "   ".to_string()); // blank is absent
        let mut held = HashMap::new();
        held.insert(names[1].to_string(), "bbb\r".to_string()); // identical once trimmed
        held.insert(names[2].to_string(), "other".to_string());
        let steps = plan(&names, &source, &held);
        let fate = |i: usize| steps.iter().find(|(n, _)| *n == names[i]).unwrap().1;
        assert_eq!(fate(0), Fate::Add);
        assert_eq!(fate(1), Fate::Same);
        assert_eq!(fate(2), Fate::Differs);
        assert_eq!(fate(3), Fate::AbsentInSource);
        assert_eq!(fate(4), Fate::AbsentInSource);
    }

    /// The refusal names the names, says what `--replace` does, and carries no value — it is built from
    /// names alone, so a value cannot reach it.
    #[test]
    fn the_differs_refusal_names_names_and_the_rotation() {
        let msg =
            differs_refusal(&[PLATFORM_KEYS[5], PLATFORM_KEYS[6]], std::path::Path::new("/p/db"));
        assert!(msg.contains(PLATFORM_KEYS[5]) && msg.contains(PLATFORM_KEYS[6]), "{msg}");
        assert!(msg.contains("--replace") && msg.contains("ROTATES"), "{msg}");
        assert!(msg.contains("Nothing was written"), "{msg}");
    }

    #[test]
    fn same_store_compares_resolved_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.db");
        std::fs::write(&a, b"").unwrap();
        let b = dir.path().join("b.db");
        std::fs::write(&b, b"").unwrap();
        assert!(same_store(&a, &a));
        assert!(same_store(&dir.path().join(".").join("a.db"), &a));
        assert!(!same_store(&a, &b));
        assert!(
            !same_store(&dir.path().join("missing.db"), &a),
            "an absent source is not the store"
        );
    }
}

/// **`rm` (decision 0144) parses its key, `--confirm` and `--dry-run`, and refuses a VALUE
/// quoting nothing** — a second positional, an inline `=`, and a dash-leading token alike — while
/// its two flags stay refused on the verbs they mean nothing to.
#[test]
fn delete_parses_its_key_and_ceremony_and_refuses_a_value_unquoted() {
    let a = parse_of(&["rm", "ACME_LIVE_API_KEY", "--confirm", "ACME_LIVE_API_KEY"]).unwrap();
    assert_eq!(a.sub, Sub::Delete);
    assert_eq!(a.key.as_deref(), Some("ACME_LIVE_API_KEY"));
    assert_eq!(a.confirm.as_deref(), Some("ACME_LIVE_API_KEY"));
    assert!(parse_of(&["rm", "K", "--dry-run"]).unwrap().dry_run);

    assert!(parse_of(&["rm"]).unwrap_err().contains("`rm` needs a credential KEY"));
    for argv in [
        &["rm", "K", "sk-live-typed"][..],
        &["rm", "K=sk-live-typed"][..],
        &["rm", "K", "-----BEGIN sk-live-typed"][..],
        &["rm", "K", "--from-env", "sk-live-typed"][..],
        // The retired spelling reads nothing after its word, so it quotes nothing either.
        &["delete", "K", "sk-live-typed"][..],
    ] {
        let err = parse_of(argv).unwrap_err();
        // secret-absent: the credential value the test planted is never quoted
        assert!(!err.contains("sk-live-typed"), "{argv:?} quoted a token: {err}");
    }
    assert!(parse_of(&["set", "K", "--confirm", "K"]).unwrap_err().contains("`secrets rm`"));
    assert!(parse_of(&["ls", "--confirm", "K"]).is_err());
}

/// **`account copy-credentials` parses its two rows, `--confirm`, `--replace` and `--dry-run`; a
/// non-integer row id quotes NOTHING; and its two row flags are refused off it.** The run
/// path (and every refusal that needs the store) is driven end to end in
/// `crates/vike-trader/tests/cli_verbs/secrets_cli/copy_credentials.rs`.
#[test]
fn copy_credentials_parses_its_rows_and_refuses_them_elsewhere() {
    let a = account_of(&[
        "copy-credentials",
        "--from-id",
        "4",
        "--to-id",
        " 9 ",
        "--confirm",
        "9",
        "--replace",
        "--dry-run",
    ])
    .unwrap();
    assert_eq!(a.sub, Sub::Account);
    assert_eq!(a.account_action.as_deref(), Some("copy-credentials"));
    assert_eq!((a.from_id, a.to_id), (Some(4), Some(9)));
    assert!(a.replace && a.dry_run);
    assert_eq!(a.confirm.as_deref(), Some("9"));

    for flag in ["--from-id", "--to-id"] {
        let err = account_of(&["copy-credentials", flag, "sk-live-typed"]).unwrap_err();
        // secret-absent: the credential value the test planted is never quoted
        assert!(!err.contains("sk-live-typed"), "{flag} quoted the token: {err}");
        assert!(err.contains("account ROW id"), "{flag}: it names what the flag takes: {err}");
        type Plane = fn(&[&str]) -> Result<Args, args::Stop>;
        for (plane, verb) in [
            (parse_of as Plane, &["ls"][..]),
            (parse_of, &["set", "API_KEY"][..]),
            (account_of, &["set-book", "--id", "1"][..]),
        ] {
            let mut argv = verb.to_vec();
            argv.extend_from_slice(&[flag, "4"]);
            let err = plane(&argv).unwrap_err();
            assert!(err.contains("copy-credentials"), "{argv:?} must be refused by name: {err}");
        }
    }
}
