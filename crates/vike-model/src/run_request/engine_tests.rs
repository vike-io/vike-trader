use super::RunEngine;

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Labelled {
    n: u8,
    #[serde(default, skip_serializing_if = "RunEngine::is_events")]
    engine: RunEngine,
}

/// **A result's label is the word in a readable document and the place in a binary body**, and the places are
/// FORMAT: `events` 0, `vector` 1. No `_` arm, so a new kind does not compile here until its place is stated.
#[test]
fn a_run_engine_is_its_word_in_json_and_its_place_in_msgpack() {
    fn place(engine: RunEngine) -> u8 {
        match engine {
            RunEngine::Events => 0,
            RunEngine::Vector => 1,
        }
    }
    for engine in RunEngine::ALL {
        let json = serde_json::to_value(engine).expect("json");
        assert_eq!(json, serde_json::json!(engine.word()), "the serde tag is the word");
        assert_eq!(serde_json::from_value::<RunEngine>(json).expect("reads"), engine);
        let packed = rmp_serde::to_vec_named(&engine).expect("msgpack");
        assert_eq!(packed, [place(engine)], "{engine}");
        assert_eq!(rmp_serde::from_slice::<RunEngine>(&packed).expect("reads"), engine);
        // the word a writer before the places put in a binary body reads too
        let named = rmp_serde::to_vec_named(engine.word()).expect("msgpack");
        assert_eq!(rmp_serde::from_slice::<RunEngine>(&named).expect("reads"), engine);
    }
    assert!(serde_json::from_str::<RunEngine>("\"fast\"").is_err(), "an unknown word is refused");
    assert!(rmp_serde::from_slice::<RunEngine>(&[9]).is_err(), "an unknown place is refused");
}

/// **A result written before the label existed reads as an event run, and an event run writes no label**: every
/// saved run and every frame of an event run keeps the bytes it had.
#[test]
fn a_result_without_the_label_is_an_event_run_and_an_event_run_writes_none() {
    let old: Labelled = serde_json::from_str(r#"{"n":1}"#).expect("an old document reads");
    assert_eq!(old, Labelled { n: 1, engine: RunEngine::Events });
    assert_eq!(serde_json::to_string(&old).expect("json"), r#"{"n":1}"#);
    let vector = Labelled { n: 1, engine: RunEngine::Vector };
    assert_eq!(serde_json::to_string(&vector).expect("json"), r#"{"n":1,"engine":"vector"}"#);
    for labelled in [old, vector] {
        let packed = rmp_serde::to_vec_named(&labelled).expect("msgpack");
        assert_eq!(rmp_serde::from_slice::<Labelled>(&packed).expect("reads"), labelled);
    }
}
