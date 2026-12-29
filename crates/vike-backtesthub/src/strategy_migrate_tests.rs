//! The server's migrate walk (`super`'s module doc), over planted SDK facts and a builder double: the pin, the diff,
//! each step built and the first that does not end the walk, a retired pin carried, the Rhai half, an unpinned text's
//! step 0 and its step into the newest SDK, and a Build that asks `migrate` (the research cloud plan's u37).

use super::*;

/// A moved text's `reached` in the screens' words, as the Studio, the CLI and the MCP show it.
fn said(reached: &vike_errors::KeptError) -> String {
    vike_backtesthub_client::document::worded(reached, &|n| {
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &n.code()))
    })
}

/// A file pinned to SDK `sdk` that reaches `vike_indicators::OldMean`.
fn file_on(sdk: u32) -> String {
    format!(
        "//! A strategy.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! sdk = {sdk}   # pinned\n//! ```\n\nuse vike_indicators::OldMean;\n\npub fn events(m: OldMean) {{}}\n"
    )
}

/// SDK 4 renamed `OldMean` to `NewMean`; SDK 5 renamed nothing.
fn tables(sdk: u32, _: &mut Vec<String>) -> Result<Vec<SdkRename>, String> {
    Ok(match sdk {
        4 => vec![SdkRename {
            kind: "struct".into(),
            old: "vike_indicators::OldMean".into(),
            new: Some("vike_indicators::NewMean".into()),
            hint: None,
        }],
        _ => Vec::new(),
    })
}

/// Every SDK builds here.
fn every(_: u32) -> Result<(), String> {
    Ok(())
}

/// [`walk`] with a log nobody reads.
fn walked(
    original: &str,
    steps: (u32, u32),
    builds_here: &dyn Fn(u32) -> Result<(), String>,
    build: &mut dyn FnMut(&str, u32) -> Result<(), String>,
) -> Result<Migration, RefusalBacktesthubMigrate> {
    walk(original, steps, builds_here, &mut tables, build, &mut Vec::new())
}

#[test]
fn the_pin_is_replaced_in_place_or_added_under_strategy() {
    let pinned = with_sdk_pin(&file_on(3), 4).expect("placed");
    assert!(pinned.contains("//! sdk = 4   # pinned\n"), "{pinned}");
    let unpinned = file_on(3).replace("//! sdk = 3   # pinned\n", "");
    let pinned = with_sdk_pin(&unpinned, 7).expect("placed");
    assert!(pinned.contains("//! [strategy]\n//! sdk = 7\n//! runs_on"), "{pinned}");
    assert!(with_sdk_pin("pub fn events() {}\n", 4).is_err(), "no header, no pin");
}

#[test]
fn the_diff_shows_each_changed_line_and_the_inserted_pin() {
    let old = file_on(3).replace("//! sdk = 3   # pinned\n", "");
    let table = tables(4, &mut Vec::new()).expect("table");
    let new =
        with_sdk_pin(&apply_edits(&old, &source_edits(&old, &table).edits), 4).expect("placed");
    assert_eq!(
        line_diff(&old, &new),
        "@@ line 5 @@\n+//! sdk = 4\n\
         @@ line 9 @@\n-use vike_indicators::OldMean;\n+use vike_indicators::NewMean;\n\
         @@ line 11 @@\n-pub fn events(m: OldMean) {}\n+pub fn events(m: NewMean) {}\n"
    );
    assert_eq!(line_diff(&old, &old), "");
}

#[test]
fn a_file_that_does_not_build_as_it_stands_is_refused_before_any_step() {
    let mut built = Vec::new();
    let refused = walked(&file_on(3), (3, 5), &every, &mut |text, _| {
        built.push(text.to_string());
        Err("error[E0425]: cannot find value `x`".to_string())
    })
    .expect_err("refused");
    let diagnostics = "error[E0425]: cannot find value `x`".to_string();
    assert_eq!(refused, RefusalBacktesthubMigrate::UnbuiltAsItStands { from: 3, diagnostics });
    assert!(refused.to_string().contains("cannot find value"), "rustc's words ride along");
    assert_eq!(built.len(), 1, "no step is tried");
}

#[test]
fn each_step_applies_its_table_and_its_pin_and_the_walk_stops_at_the_first_that_does_not_build() {
    let mut builds = Vec::new();
    let migration = walked(&file_on(3), (3, 6), &every, &mut |text, sdk| {
        builds.push(sdk);
        if text.contains("sdk = 6") { Err("error: SDK 6 refused".to_string()) } else { Ok(()) }
    })
    .expect("walked");
    assert_eq!(migration.reached, 5);
    assert_eq!(migration.text, file_on(5).replace("OldMean", "NewMean"));
    assert!(migration.stopped.as_deref().is_some_and(|why| why.contains("SDK 6 refused")));
    assert_eq!(builds, [3, 4, 5, 6], "as it stands, then SDK 4, 5 and 6, each against its own SDK");
}

/// **A pin this server retired is what migrate is for**: the text cannot be built as it stands, so the walk starts
/// unchecked, a retired step is applied unchecked, and the first SDK that builds here checks them all.
#[test]
fn a_retired_pin_and_a_retired_step_are_carried_to_the_first_sdk_that_builds() {
    let retired_below_five =
        |sdk: u32| if sdk < 5 { Err(format!("SDK {sdk} is retired")) } else { Ok(()) };
    let mut built = Vec::new();
    let migration = walked(&file_on(3), (3, 6), &retired_below_five, &mut |text, _| {
        built.push(text.to_string());
        Ok(())
    })
    .expect("walked");
    assert_eq!(migration.reached, 6);
    assert_eq!(migration.text, file_on(6).replace("OldMean", "NewMean"));
    assert_eq!(migration.stopped, None);
    assert_eq!(built.len(), 2, "SDK 5 and 6 only: 3 and 4 do not build here");
    assert!(built[0].contains("NewMean"), "SDK 4's rename reached the first build");

    // ...and when the first SDK that builds refuses the text, nothing was checked: no step kept.
    let migration =
        walked(&file_on(3), (3, 5), &retired_below_five, &mut |_, _| Err("error: no".to_string()))
            .expect("walked");
    assert_eq!((migration.reached, migration.text), (3, file_on(3)));
}

/// **The step into SDK 5 carries decision 0305's one word for changing a resting order**: the rows `xtask
/// sdk-renames sdk-4` writes for `OrderBroker::amend` (a trait method, reached by a method call) and
/// `amend_mode_for` (a function of a renamed module) rewrite an sdk-4 file's `.amend(` and its `amend_mode_for`
/// import and call.
#[test]
fn the_step_into_sdk_5_rewrites_the_amend_call_and_amend_mode_for() {
    let rows = vec![
        SdkRename {
            kind: "fn".into(),
            old: "vike_model::strategy::OrderBroker::amend".into(),
            new: Some("vike_model::strategy::OrderBroker::modify".into()),
            hint: None,
        },
        SdkRename {
            kind: "fn".into(),
            old: "vike_venues::venue_amend_mode::amend_mode_for".into(),
            new: Some("vike_venues::venue_modify_mode::modify_mode_for".into()),
            hint: None,
        },
    ];
    let file = "//! A maker.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! sdk = 4\n//! ```\n\n\
                use vike_model::OrderBroker;\nuse vike_venues::venue_amend_mode::amend_mode_for;\n\n\
                pub fn reprice<B: OrderBroker>(broker: &mut B, venue: &str, kind: &vike_model::OrderType) {\n    \
                if amend_mode_for(venue, kind).is_some() {\n        broker.amend(\"bid\", None, Some(1.0), None);\n    }\n}\n";
    let migration = walk(
        file,
        (4, 5),
        &every,
        &mut |_, _| Ok(rows.clone()),
        &mut |_, _| Ok(()),
        &mut Vec::new(),
    )
    .expect("walked");
    let expected = file
        .replace("sdk = 4", "sdk = 5")
        .replace("venue_amend_mode::amend_mode_for", "venue_modify_mode::modify_mode_for")
        .replace("if amend_mode_for(", "if modify_mode_for(")
        .replace("broker.amend(", "broker.modify(");
    assert_eq!((migration.reached, migration.text), (5, expected));
}

/// A server holding SDK 4, whose step from SDK 3 carries `rhai` rows, every SDK building.
fn rhai_server(rhai: Vec<RhaiRename>) -> MigrationSdks {
    MigrationSdks {
        installed: vec![(4, Ok(()))],
        steps: BTreeMap::from([(4, Ok(StepRenames { rust: Vec::new(), rhai }))]),
        symbol_rows: BTreeSet::from([4]),
    }
}

fn rhai(kind: &str, old: &str, new: &str) -> RhaiRename {
    RhaiRename { kind: kind.into(), old: old.into(), new: Some(new.into()) }
}

/// [`migrate_with`] of the `.rhai` text `script` over `sdks`, which builds nothing.
fn migrate_rhai(
    sdks: &MigrationSdks,
    script: &str,
) -> Result<WireMigratedStrategyFile, RefusalBacktesthubMigrate> {
    migrate_with("s.rhai", script, None, sdks, &mut |_, _| panic!("a Rhai script builds nothing"))
}

/// The script the Rhai cases start from: a renamed function, a renamed indicator (bare and per line), and `close`,
/// which this server binds today.
const SCRIPT: &str = "fn on_bar(strategy) {\n    let s = old_signal(1);\n    let k = oldosc_k(14) + oldosc(14);\n    if close() > 0.0 { }\n}\n";

/// **A Rhai rename and a removed item with a replacement, then a second run that changes nothing**: an old name is
/// rewritten only while it resolves to nothing, which lets every table be applied again; a row whose old name this
/// server binds is left alone.
#[test]
fn a_rhai_script_takes_its_renames_once_and_a_second_run_changes_nothing() {
    let sdks = rhai_server(vec![
        rhai("fn", "old_signal", "new_signal"),
        rhai("indicator", "oldosc", "new_osc"),
        rhai("fn", "close", "flatten"),
    ]);
    let moved = migrate_rhai(&sdks, SCRIPT).expect("migrated");
    let expected = SCRIPT
        .replace("old_signal", "new_signal")
        .replace("oldosc_k", "new_osc_k")
        .replace("oldosc(", "new_osc(");
    assert_eq!(moved.text, expected);
    assert!(moved.text.contains("close()"), "a name this server binds is never renamed away");
    assert_eq!(
        moved.reached,
        RefusalBacktesthubLegacy::kept(&NoteBacktesthubMigrateReached::RhaiRenames { sdk: 4 })
    );
    assert_eq!(said(&moved.reached), "the renames through SDK 4");
    assert!(!moved.diff.is_empty());
    let again = migrate_rhai(&sdks, &moved.text).expect("migrated again");
    assert_eq!(
        (again.text.as_str(), again.diff.as_str()),
        (expected.as_str(), ""),
        "the second run"
    );
}

/// **The edits leave a script that does not parse**: refused in words.
#[test]
fn a_rhai_script_the_renames_would_break_is_refused() {
    let refused = migrate_rhai(&rhai_server(vec![rhai("fn", "old_signal", "let")]), SCRIPT)
        .expect_err("refused");
    assert_eq!(refused.id(), RefusalBacktesthubMigrateId::RhaiBroken, "{refused}");
}

/// **A property row never rewrites the script's own field**: `get size` renamed to `quantity` leaves the user's map
/// field `state.size` as it was (the log carries a hint naming the line), while a function row is still applied.
#[test]
fn a_user_map_field_named_like_a_renamed_property_stays_untouched() {
    let script = "fn on_bar(strategy) {\n    let state = #{ size: 1 };\n    let n = state.size + old_signal(1);\n}\n";
    let sdks =
        rhai_server(vec![rhai("get", "size", "quantity"), rhai("fn", "old_signal", "new_signal")]);
    let moved = migrate_rhai(&sdks, script).expect("migrated");
    assert_eq!(moved.text, script.replace("old_signal", "new_signal"), "the field stays `size`");
    assert!(moved.log.iter().any(|line| line.contains("hint: line 3: `size`")), "{:?}", moved.log);
}

/// An unpinned text whose state hooks are `save` and `load`, in the JSON signature of before `ABI_VERSION` 15.
fn unpinned_with(save: &str, load: &str) -> String {
    format!(
        "//! A strategy.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! ```\n\nimpl<B: OrderBroker> Strategy<B> for S {{\n    fn save_state(&self) -> Option<serde_json::Value> {{\n        {save}\n    }}\n    fn load_state(&mut self, state: &serde_json::Value) {{\n        {load}\n    }}\n}}\n"
    )
}

/// The shipped makers' shapes.
const SAVE: &str = "serde_json::to_value(&self.n).ok()";
const LOAD: &str = "if let Ok(n) = serde_json::from_value(state.clone()) { self.n = n; }";

/// **An unpinned text on the JSON state signature is carried onto `StrategyState`**, built once on the builder's
/// newest SDK, and the result, migrated again, is refused with nothing to carry.
#[test]
fn an_unpinned_texts_json_state_is_carried_once_and_a_second_run_changes_nothing() {
    let old = unpinned_with(SAVE, LOAD);
    let expected = old
        .replace("Option<serde_json::Value>", "Option<vike_model::StrategyState>")
        .replace(SAVE, "vike_model::StrategyState::of(&self.n).ok()")
        .replace("&serde_json::Value", "&vike_model::StrategyState")
        .replace("serde_json::from_value(state.clone())", "state.read()")
        .replace(
            "&vike_model::StrategyState) {",
            "&vike_model::StrategyState) -> Result<(), vike_model::StrategyStateRefusal> {",
        )
        .replace("{ self.n = n; }\n    }", "{ self.n = n; }\n        Ok(())\n    }");
    let mut built = Vec::new();
    let sdks = MigrationSdks::default();
    let moved = migrate_with("s.rs", &old, None, &sdks, &mut |text, sdk| {
        built.push((text.to_string(), sdk));
        Ok(())
    })
    .expect("carried");
    assert_eq!(moved.text, expected);
    assert_eq!(built, [(expected.clone(), None)], "built once, on the builder's newest SDK");
    let again = migrate_with("s.rs", &moved.text, None, &sdks, &mut |_, _| Ok(()))
        .expect_err("nothing to carry");
    assert_eq!(again, RefusalBacktesthubMigrate::UnpinnedNothing { file: "s.rs".into() });
    let refused = unpinned("s.rs", &old, &state_edits(&old), &SourceEdits::default(), Some(4))
        .expect_err("refused");
    assert_eq!(refused, RefusalBacktesthubMigrate::UnpinnedTarget { file: "s.rs".into() });
}

/// A server holding SDK 14 and 15, the step into 15 renaming the `Strategy` hook `on_quote_tick` to `on_tick_quote`
/// (sdk-15's hook renames, as `xtask sdk-renames` writes a trait member's row).
fn server_of_14_and_15() -> MigrationSdks {
    let hook = SdkRename {
        kind: "fn".into(),
        old: "vike_model::strategy::Strategy::on_quote_tick".into(),
        new: Some("vike_model::strategy::Strategy::on_tick_quote".into()),
        hint: None,
    };
    MigrationSdks {
        installed: vec![(14, Ok(())), (15, Ok(()))],
        steps: BTreeMap::from([(15, Ok(StepRenames { rust: vec![hook], rhai: Vec::new() }))]),
        symbol_rows: BTreeSet::from([14, 15]),
    }
}

/// An unpinned text implementing the `Strategy` hook `hook`.
fn unpinned_hook(hook: &str) -> String {
    format!(
        "//! A strategy.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! ```\n\nimpl<B: OrderBroker> Strategy<B> for S {{\n    fn {hook}(&mut self, broker: &mut B, q: &TickQuote) {{}}\n}}\n"
    )
}

/// The builder double of a walk that must build nothing.
fn unbuilt(_: &str, _: Option<u32>) -> Result<(), String> {
    panic!("a refused text is never built")
}

/// **An unpinned text takes the step into the newest SDK**: it builds on SDK 15, so it was written against SDK 14,
/// and the step's renames carry its `on_quote_tick` to `on_tick_quote`. It stays unpinned, is built once on the
/// builder's newest SDK, and reaches SDK 15; migrated again, it has nothing to rename and is refused.
#[test]
fn an_unpinned_text_takes_the_renames_of_the_step_into_the_newest_sdk() {
    let (old, sdks) = (unpinned_hook("on_quote_tick"), server_of_14_and_15());
    let mut built = Vec::new();
    let moved = migrate_with("s.rs", &old, None, &sdks, &mut |text, sdk| {
        built.push((text.to_string(), sdk));
        Ok(())
    })
    .expect("renamed");
    let expected = unpinned_hook("on_tick_quote");
    assert_eq!(moved.text, expected, "renamed and still unpinned");
    assert_eq!(built, [(expected, None)], "built once, on the builder's newest SDK");
    assert_eq!((said(&moved.reached).as_str(), moved.stopped), ("SDK 15", None));
    assert!(moved.diff.contains("+    fn on_tick_quote("), "{}", moved.diff);
    let again = migrate_with("s.rs", &moved.text, None, &sdks, &mut unbuilt).expect_err("again");
    assert_eq!(again, RefusalBacktesthubMigrate::UnpinnedNothing { file: "s.rs".into() });
}

/// **An unpinned text that writes no renamed name is left as it is**: nothing carried, nothing renamed, nothing built,
/// so no text comes back to write. A target asked of a text the step would rename is still refused.
#[test]
fn an_unpinned_text_with_nothing_to_rename_is_unchanged() {
    let (text, sdks) = (unpinned_hook("on_bar_step"), server_of_14_and_15());
    let refused = migrate_with("s.rs", &text, None, &sdks, &mut unbuilt).expect_err("refused");
    assert_eq!(refused, RefusalBacktesthubMigrate::UnpinnedNothing { file: "s.rs".into() });
    let old = unpinned_hook("on_quote_tick");
    let targeted = migrate_with("s.rs", &old, Some(15), &sdks, &mut unbuilt).expect_err("target");
    assert_eq!(targeted, RefusalBacktesthubMigrate::UnpinnedTarget { file: "s.rs".into() });
}

/// **A body of no shape the state rule rewrites is left unchanged**, the refusal naming the hints (which name its
/// line).
#[test]
fn an_unpinned_text_whose_state_body_is_unrecognized_is_refused() {
    let old = unpinned_with(SAVE, "self.n = state[\"n\"].as_u64().unwrap_or(0);");
    let hints = state_edits(&old).hints;
    assert!(hints.len() == 1 && hints[0].starts_with("line 12: `load_state`"), "{hints:?}");
    let refused = migrate_with("s.rs", &old, None, &MigrationSdks::default(), &mut |_, _| Ok(()))
        .expect_err("refused");
    assert_eq!(refused, RefusalBacktesthubMigrate::UnpinnedHinted { file: "s.rs".into() });
}

/// A server holding SDK 4 and 5, SDK 3 retired, the step into 4 renaming `OldMean`, every row `Symbol`'s.
fn server_of_4_and_5() -> MigrationSdks {
    let step4 = StepRenames { rust: tables(4, &mut Vec::new()).expect("table"), rhai: Vec::new() };
    MigrationSdks {
        installed: vec![(3, Err("SDK 3 is retired".into())), (4, Ok(())), (5, Ok(()))],
        steps: BTreeMap::from([(4, Ok(step4))]),
        symbol_rows: BTreeSet::from([3, 4, 5]),
    }
}

/// **A pinned text moves to the newest SDK by default**: each step built against its own SDK, the answer's diff
/// and reached SDK, a step with no table on the server said in the log, and a target below the pin refused.
#[test]
fn a_pinned_text_moves_to_the_newest_sdk_and_says_each_step() {
    let mut builds = Vec::new();
    let moved =
        migrate_with("trend/s.rs", &file_on(3), None, &server_of_4_and_5(), &mut |_, sdk| {
            builds.push(sdk);
            Ok(())
        })
        .expect("moved");
    assert_eq!(moved.text, file_on(5).replace("OldMean", "NewMean"));
    assert_eq!((said(&moved.reached).as_str(), moved.stopped), ("SDK 5", None));
    assert_eq!(builds, [Some(4), Some(5)], "SDK 3 is retired: the walk starts unchecked");
    assert!(moved.diff.contains("+use vike_indicators::NewMean;"), "{}", moved.diff);
    let log = moved.log.join("\n");
    assert!(log.contains("SDK 3, the pin, does not build here"), "{log}");
    assert!(log.contains("no rename table of the step into SDK 5 is on this server"), "{log}");
    let refuse = |file: &str, text: &str, to| {
        migrate_with(file, text, to, &server_of_4_and_5(), &mut |_, _| Ok(())).expect_err("refused")
    };
    let backwards =
        RefusalBacktesthubMigrate::Backwards { file: "trend/s.rs".into(), from: 5, to: 4 };
    assert_eq!(refuse("trend/s.rs", &file_on(5), Some(4)), backwards);
    let unbuilt = refuse("trend/s.rs", &file_on(4), Some(6));
    assert_eq!(unbuilt.id(), RefusalBacktesthubMigrateId::TargetUnbuilt, "{unbuilt}");
    let txt = RefusalBacktesthubMigrate::NotAStrategyFile { file: "trend/s.txt".into() };
    assert_eq!(refuse("trend/s.txt", "x", None), txt);
}

/// **An entry still named `rule` or `build` is renamed `events` at ANY pin** (step 0's entry rule; the name is the
/// builder's, no SDK's): a text on the newest SDK already is built once on its own SDK and answered renamed, its pin
/// untouched; an unpinned one is built on the builder's newest and stays unpinned; a text on an older pin is renamed
/// before its walk's first build; and a second run finds nothing.
#[test]
fn an_old_entry_name_is_renamed_at_any_pin_and_a_second_run_changes_nothing() {
    let sdks = server_of_4_and_5();
    let old = |sdk: u32| file_on(sdk).replace("pub fn events(", "pub fn rule(");
    let mut built = Vec::new();
    let moved = migrate_with("trend/s.rs", &old(5), None, &sdks, &mut |text, sdk| {
        built.push((text.to_string(), sdk));
        Ok(())
    })
    .expect("renamed");
    assert_eq!(moved.text, file_on(5), "the entry alone, the pin as it was");
    assert_eq!(built, [(file_on(5), Some(5))], "built once, on its own SDK");
    assert_eq!((said(&moved.reached).as_str(), moved.stopped.as_deref()), ("SDK 5", None));
    assert_eq!(
        moved.diff,
        "@@ line 11 @@\n-pub fn rule(m: OldMean) {}\n+pub fn events(m: OldMean) {}\n"
    );
    let log = moved.log.join("\n");
    assert!(log.contains("the entry is named `events` now, 1 edit(s)"), "{log}");
    let again = migrate_with("trend/s.rs", &moved.text, None, &sdks, &mut unbuilt).expect("again");
    assert_eq!((again.text, again.diff), (file_on(5), String::new()), "nothing to move");

    // An older pin: the walk's first build, the text "as it stands", is the renamed text's.
    let mut first = None;
    let moved = migrate_with("trend/s.rs", &old(4), None, &sdks, &mut |text, _| {
        first.get_or_insert_with(|| text.to_string());
        Ok(())
    })
    .expect("moved");
    assert_eq!(first, Some(file_on(4)), "as it stands is after step 0");
    assert_eq!(moved.text, file_on(5));

    // No pin: a `Strategy` file's `build`, renamed, built on the builder's newest, left unpinned.
    let bare = "//! A strategy.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"backtest\"\n//! ```\n\n\
                pub fn build<B: OrderBroker + 'static>(p: &Params) {}\n";
    let renamed = bare.replace("pub fn build<", "pub fn events<");
    let mut built = Vec::new();
    let moved = migrate_with("s.rs", bare, None, &sdks, &mut |text, sdk| {
        built.push((text.to_string(), sdk));
        Ok(())
    })
    .expect("renamed");
    assert_eq!(moved.text, renamed);
    assert_eq!(built, [(renamed.clone(), None)]);
    assert_eq!(
        said(&moved.reached),
        "the entry's name, the state of ABI 15 and 17 and the `Symbol` rows"
    );
    let again = migrate_with("s.rs", &renamed, None, &sdks, &mut unbuilt).expect_err("again");
    assert_eq!(again, RefusalBacktesthubMigrate::UnpinnedNothing { file: "s.rs".into() });
}

/// The builder double of a Build: the text pinning SDK 3 is refused as an SDK this server does not build, any text
/// holding `broken` is a compile error, every other text builds, its sha256 the text's.
fn builder(text: &str, _: Option<u32>) -> Result<BuiltFile, CarriedRefusal> {
    if text.contains("sdk = 3") {
        let why = "SDK 3 is retired: move the file to SDK 5".to_string();
        return Err(CarriedRefusal::new(Some("strategy.build.sdk_unusable".into()), why));
    }
    if text.contains("broken") {
        return Err(CarriedRefusal::new(
            Some("strategy.build.compile_failed".into()),
            "E0425".into(),
        ));
    }
    let sha256 = vike_hub_protocol::hash::sha256_hex(text.as_bytes());
    Ok(BuiltFile { sha256, artifact: String::new(), cpu_ms: 0 })
}

/// **A Build that asks `migrate` moves a text whose pin the server no longer builds, IN MEMORY** (the research cloud
/// plan's u37): the moved text built and answered with its sha256, the original untouched; without `migrate`, with
/// a picked SDK, or for a text that does not compile, the refusal stands as it was.
#[test]
fn a_build_that_asks_migrate_builds_the_text_moved_off_a_retired_pin() {
    let sdks = || -> Result<MigrationSdks, RefusalBacktesthubMigrate> { Ok(server_of_4_and_5()) };
    let ask = |text: &str, sdk, migrate| {
        build_or_migrate_with("trend/s.rs", text, sdk, migrate, &sdks, &mut builder)
            .map_err(|refusal| refusal.rendered())
    };
    let (sha256, moved) = ask(&file_on(3), None, true).expect("built after the move");
    let moved = moved.expect("the moved text rides along");
    assert_eq!(moved.text, file_on(5).replace("OldMean", "NewMean"));
    assert_eq!(
        sha256,
        vike_hub_protocol::hash::sha256_hex(moved.text.as_bytes()),
        "the moved text's"
    );
    assert_eq!(ask(&file_on(4), None, true).map(|(_, moved)| moved), Ok(None), "a pin built here");
    let as_it_was = "error [strategy.build.sdk_unusable]: SDK 3 is retired: move the file to SDK 5";
    for (sdk, migrate) in [(None, false), (Some(3), true)] {
        assert_eq!(ask(&file_on(3), sdk, migrate), Err(as_it_was.to_string()), "{sdk:?} {migrate}");
    }
    let broken = file_on(4).replace("pub fn events", "broken\npub fn events");
    let refused = ask(&broken, None, true).expect_err("a compile error is the text's own");
    assert!(refused.contains("strategy.build.compile_failed"), "{refused}");
    // A pinned text the move cannot carry past a step answers the pin's refusal, and why the move did not help.
    let stuck =
        file_on(3).replace("pub fn events(m: OldMean) {}", "pub fn events(m: OldMean) {}\nbroken");
    let refused = ask(&stuck, None, true).expect_err("the move does not build");
    assert!(refused.starts_with("error [strategy.build.sdk_unusable]"), "{refused}");
    assert!(refused.contains("Moved in memory to this server's newest SDK"), "{refused}");
}

/// Every `reached` note writes the words the walk wrote before it was typed, and its code alone renders back to them
/// through the screens' table (decision 0319): what an answer that carries the id would show.
#[test]
fn every_reached_note_renders_back_to_the_walks_words() {
    let notes = [
        (NoteBacktesthubMigrateReached::Sdk { sdk: 7 }, "SDK 7".to_string()),
        (NoteBacktesthubMigrateReached::Sdk { sdk: u32::MAX }, format!("SDK {}", u32::MAX)),
        (
            NoteBacktesthubMigrateReached::RhaiRenames { sdk: 4 },
            "the renames through SDK 4".to_string(),
        ),
        (
            NoteBacktesthubMigrateReached::StepZero,
            "the entry's name, the state of ABI 15 and 17 and the `Symbol` rows".to_string(),
        ),
    ];
    let ids: std::collections::BTreeSet<_> =
        notes.iter().map(|(note, _)| note.id().word()).collect();
    assert_eq!(ids.len(), NoteBacktesthubMigrateReachedId::ALL.len(), "every variant is pinned");
    for (note, words) in &notes {
        assert_eq!(&note.to_string(), words, "{note:?}");
        let code = vike_errors::ErrorEnum::checked_error(note).expect("renders back");
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)).as_ref(),
            Some(words),
            "{note:?} through the table"
        );
    }
}
