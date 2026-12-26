//! `vike_model::host_build::state_signature` on planted files: the shipped makers' JSON state shapes
//! (and `json!`, a turbofish, an unused parameter) move onto `StrategyState` exactly as the makers did,
//! a `load_state` that returns nothing (the JSON one, or 15's) answers 17's `Result`,
//! a body of any other shape draws a hint on its line and is not touched, a second pass finds nothing,
//! and only a `Strategy` impl is read. Whether the result BUILDS is the builder's lane test
//! (`crates/vike-strategy-builder/tests/build_errors.rs`'s
//! `a_file_on_the_json_state_signature_draws_the_migrate_hint_and_its_migration_builds`).

use vike_model::host_build::moved_name::source_hints;
use vike_model::host_build::source_edits::{SourceEdits, apply_edits};
use vike_model::host_build::state_signature::{state_edits, state_hint};

/// The file `state_edits` turns `source` into.
fn migrated(source: &str) -> String {
    apply_edits(source, &state_edits(source).edits)
}

/// What a `load_state` returns since `ABI_VERSION` 17, as the rule writes it after the parameters.
const RESULT: &str = " -> Result<(), vike_model::StrategyStateRefusal>";

/// The shapes `strategies/market_making/spread_maker.rs` had before `ABI_VERSION` 15.
const MAKER: &str = r#"use vike_model::{OrderBroker, Strategy};

pub struct Maker {
    seen: usize,
}

impl<B: OrderBroker> Strategy<B> for Maker {
    fn save_state(&self) -> Option<serde_json::Value> {
        let dto = Saved { v: 1, seen: self.seen };
        serde_json::to_value(&dto).ok()
    }

    fn load_state(&mut self, state: &serde_json::Value) {
        // serde_json::from_value(state.clone()) in a comment stays
        let dto: Saved = match serde_json::from_value(state.clone()) {
            Ok(dto) => dto,
            Err(err) => {
                tracing::warn!(%err, "serde_json::Value in a string stays");
                return;
            }
        };
        self.seen = dto.seen;
    }
}
"#;

#[test]
fn the_makers_shapes_move_onto_the_state_type_as_the_makers_did() {
    let expected = MAKER
        .replace(
            "fn save_state(&self) -> Option<serde_json::Value>",
            "fn save_state(&self) -> Option<vike_model::StrategyState>",
        )
        .replace("serde_json::to_value(&dto).ok()", "vike_model::StrategyState::of(&dto).ok()")
        .replace(
            "state: &serde_json::Value)",
            &format!("state: &vike_model::StrategyState){RESULT}"),
        )
        .replace("match serde_json::from_value(state.clone())", "match state.read()")
        .replace("return;", "return Ok(());")
        .replace("self.seen = dto.seen;\n    }", "self.seen = dto.seen;\n        Ok(())\n    }");
    assert_eq!(migrated(MAKER), expected);
    assert!(expected.contains("// serde_json::from_value(state.clone()) in a comment stays"));
    assert!(state_edits(MAKER).hints.is_empty(), "{:?}", state_edits(MAKER).hints);
}

#[test]
fn json_a_turbofish_and_an_unused_parameter_are_carried_too() {
    let source = "impl<B: vike_model::OrderBroker> vike_model::Strategy<B> for Counter {\n\
                  \x20   fn save_state(&self) -> Option<::serde_json::Value> {\n\
                  \x20       Some(serde_json::json!({ \"n\": self.n }))\n\
                  \x20   }\n\
                  \x20   fn load_state(&mut self, _state: &Value) {}\n\
                  }\n\
                  impl<B: vike_model::OrderBroker> vike_model::Strategy<B> for Typed {\n\
                  \x20   fn load_state(&mut self, s: &serde_json::Value) {\n\
                  \x20       if let Ok(n) = serde_json::from_value::<Vec<u64>>(s.to_owned()) { self.n = n; }\n\
                  \x20   }\n\
                  }\n";
    let expected = "impl<B: vike_model::OrderBroker> vike_model::Strategy<B> for Counter {\n\
                    \x20   fn save_state(&self) -> Option<vike_model::StrategyState> {\n\
                    \x20       Some(vike_model::StrategyState::from_json_value(&serde_json::json!({ \"n\": self.n })))\n\
                    \x20   }\n\
                    \x20   fn load_state(&mut self, _state: &vike_model::StrategyState) -> Result<(), vike_model::StrategyStateRefusal> { Ok(()) }\n\
                    }\n\
                    impl<B: vike_model::OrderBroker> vike_model::Strategy<B> for Typed {\n\
                    \x20   fn load_state(&mut self, s: &vike_model::StrategyState) -> Result<(), vike_model::StrategyStateRefusal> {\n\
                    \x20       if let Ok(n) = s.read::<Vec<u64>>() { self.n = n; }\n\
                    \x20       Ok(())\n\
                    \x20   }\n\
                    }\n";
    assert_eq!(migrated(source), expected);
}

/// **A `load_state` on 15's signature, which returns nothing, answers 17's `Result`**: each bare `return;`
/// returns `Ok(())`, a tail expression becomes a statement, and the body ends with `Ok(())`, so it accepts
/// every state it accepted; a one-line body keeps its line.
#[test]
fn a_load_state_that_returns_nothing_answers_the_result_and_accepts_what_it_accepted() {
    let source = "impl<B: OrderBroker> Strategy<B> for Fifteen {\n\
                  \x20   fn load_state(&mut self, state: &vike_model::StrategyState) {\n\
                  \x20       let Ok(n) = state.read() else {\n\
                  \x20           return;\n\
                  \x20       };\n\
                  \x20       self.n = n\n\
                  \x20       // a comment after the last statement stays after `Ok(())`\n\
                  \x20   }\n\
                  }\n\
                  impl<B: OrderBroker> Strategy<B> for OneLine {\n\
                  \x20   fn load_state(&mut self, _state: &vike_model::StrategyState) { self.n = 1; }\n\
                  }\n";
    let expected = "impl<B: OrderBroker> Strategy<B> for Fifteen {\n\
                    \x20   fn load_state(&mut self, state: &vike_model::StrategyState) -> Result<(), vike_model::StrategyStateRefusal> {\n\
                    \x20       let Ok(n) = state.read() else {\n\
                    \x20           return Ok(());\n\
                    \x20       };\n\
                    \x20       self.n = n;\n\
                    \x20       Ok(())\n\
                    \x20       // a comment after the last statement stays after `Ok(())`\n\
                    \x20   }\n\
                    }\n\
                    impl<B: OrderBroker> Strategy<B> for OneLine {\n\
                    \x20   fn load_state(&mut self, _state: &vike_model::StrategyState) -> Result<(), vike_model::StrategyStateRefusal> { self.n = 1; Ok(()) }\n\
                    }\n";
    let found = state_edits(source);
    assert!(found.hints.is_empty(), "{:?}", found.hints);
    assert!(found.edits.iter().all(|e| e.hint.contains("since ABI 17")), "{:?}", found.edits);
    assert_eq!(migrated(source), expected);
    assert_eq!(state_edits(expected), SourceEdits::default(), "a second pass finds nothing");
}

/// A `load_state` that returns nothing but whose body `return`s a value is left as it is, with a hint naming
/// its line and 17's signature.
#[test]
fn a_load_state_returning_a_value_draws_the_result_hint_and_is_not_touched() {
    let source = "impl<B: OrderBroker> Strategy<B> for Early {\n\
                  \x20   fn load_state(&mut self, state: &vike_model::StrategyState) {\n\
                  \x20       return self.restore(state);\n\
                  \x20   }\n\
                  }\n";
    let found = state_edits(source);
    assert_eq!(found.edits, Vec::new(), "nothing is edited");
    assert_eq!(found.hints.len(), 1, "{:?}", found.hints);
    assert!(
        found.hints[0].starts_with(
            "line 2: `load_state` answers `Result<(), vike_model::StrategyStateRefusal>` since ABI 17"
        ) && found.hints[0].contains(&format!(
            "write `fn load_state(&mut self, state: &vike_model::StrategyState){RESULT}`"
        )),
        "{}",
        found.hints[0]
    );
    assert!(state_hint(source).is_some_and(|h| h.contains("since ABI 17")));
}

/// **An unrecognized body is left exactly as it is**, with a hint naming its line and the new
/// signature: a `save_state` that builds its document by hand, a `load_state` that indexes it.
#[test]
fn a_body_of_another_shape_draws_a_hint_on_its_line_and_is_not_touched() {
    let source = "impl<B: OrderBroker> Strategy<B> for Hand {\n\
                  \x20   fn save_state(&self) -> Option<serde_json::Value> {\n\
                  \x20       let mut v = serde_json::json!({});\n\
                  \x20       v[\"n\"] = self.n.into();\n\
                  \x20       Some(v)\n\
                  \x20   }\n\
                  \x20   fn load_state(&mut self, state: &serde_json::Value) {\n\
                  \x20       self.n = state[\"n\"].as_u64().unwrap_or(0);\n\
                  \x20   }\n\
                  }\n";
    let found = state_edits(source);
    assert_eq!(found.edits, Vec::new(), "nothing is edited");
    assert_eq!(migrated(source), source);
    assert_eq!(found.hints.len(), 2, "{:?}", found.hints);
    assert!(
        found.hints[0]
            .starts_with("line 2: `save_state` returns `Option<vike_model::StrategyState>`")
            && found.hints[0]
                .contains("write `fn save_state(&self) -> Option<vike_model::StrategyState>`"),
        "{}",
        found.hints[0]
    );
    assert!(
        found.hints[1].starts_with("line 7: `load_state` takes `&vike_model::StrategyState`")
            && found.hints[1].contains(&format!(
                "write `fn load_state(&mut self, state: &vike_model::StrategyState){RESULT}`"
            )),
        "{}",
        found.hints[1]
    );
}

#[test]
fn a_second_pass_finds_nothing() {
    for source in [MAKER.to_string(), migrated(MAKER)] {
        let once = migrated(&source);
        assert_eq!(state_edits(&once), SourceEdits::default(), "{once}");
        assert_eq!(state_hint(&once), None);
    }
}

/// An inherent helper of the same name is the file's own: only a `Strategy` impl is read.
#[test]
fn an_inherent_helper_of_the_same_name_is_not_touched() {
    let source = "impl Ledger {\n\
                  \x20   fn save_state(&self) -> Option<serde_json::Value> { serde_json::to_value(&self.0).ok() }\n\
                  }\n";
    assert_eq!(state_edits(source), SourceEdits::default());
    assert_eq!(state_hint(source), None);
}

/// The builder's line names the change and the command, for an edit or a hint alike, and only for a
/// file still on the JSON signature.
#[test]
fn the_builders_hint_names_the_change_and_the_migrate_command() {
    let hint = state_hint(MAKER).expect("the JSON signature draws it");
    assert!(
        hint.contains("`vike_model::StrategyState` (msgpack) since ABI 15")
            && hint.contains("`vike-trader strategy migrate <file>`"),
        "{hint}"
    );
    assert_eq!(source_hints(MAKER), vec![hint.clone()], "the builder prints it after rustc's text");
    let by_hand = "impl<B: OrderBroker> Strategy<B> for H {\n\
                   \x20   fn load_state(&mut self, state: &serde_json::Value) { self.f(state) }\n\
                   }\n";
    assert_eq!(state_hint(by_hand), Some(hint));
    assert_eq!(state_hint(&migrated(MAKER)), None);
}
