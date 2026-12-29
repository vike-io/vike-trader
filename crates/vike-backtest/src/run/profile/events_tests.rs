//! `[run] events`: the three words, the refusal of another, and the refusal of a word no driver serves yet at a
//! door.

use super::*;

#[test]
fn events_mode_reads_the_three_words() {
    assert_eq!(events_mode(None).unwrap(), EventsEngine::Simulator);
    assert_eq!(events_mode(Some("simulator")).unwrap(), EventsEngine::Simulator);
    assert_eq!(events_mode(Some(" Core ")).unwrap(), EventsEngine::Core);
    assert_eq!(events_mode(Some("both")).unwrap(), EventsEngine::Both);
    assert_eq!(EventsEngine::default(), EventsEngine::Simulator);
}

#[test]
fn an_unknown_events_word_is_refused_by_name() {
    let refused = events_mode(Some("vector")).unwrap_err();
    let HarnessError::Validation(refusal) = &refused else {
        panic!("a refusal of the profile, got {refused:?}");
    };
    assert_eq!(refusal.id().word(), "profile.run.events.unknown");
    assert_eq!(
        refusal.to_string(),
        "unknown run.events \"vector\" (want simulator | core | both; absent = simulator, the \
         event simulator every run took before the key existed)"
    );
}

/// `core` and `both` run at the bar door, `core` at each door that runs many too (a sweep, a walk-forward, a permutation
/// test), where `both` is refused by its own words; the tick door refuses each by name.
#[test]
fn a_word_whose_driver_is_not_built_is_refused_at_every_door_by_name() {
    assert_eq!(refuse_unbuilt_events(Some("core"), EventsDoor::Bars), Ok(EventsEngine::Core));
    assert_eq!(refuse_unbuilt_events(Some("both"), EventsDoor::Bars), Ok(EventsEngine::Both));
    for door in [EventsDoor::Sweep, EventsDoor::WalkForward, EventsDoor::Permutation] {
        assert_eq!(refuse_unbuilt_events(Some("core"), door), Ok(EventsEngine::Core), "{door}");
        assert_eq!(
            refuse_unbuilt_events(Some("both"), door),
            Err(HarnessError::from(RefusalBacktestProfile::RunEventsBothOneRun { door }))
        );
    }
    for door in EventsDoor::ALL {
        assert_eq!(refuse_unbuilt_events(None, door), Ok(EventsEngine::Simulator));
        assert_eq!(refuse_unbuilt_events(Some("simulator"), door), Ok(EventsEngine::Simulator));
        for word in [EventsEngine::Core, EventsEngine::Both] {
            if door != EventsDoor::Ticks {
                continue;
            }
            let refused = refuse_unbuilt_events(Some(word.word()), door).unwrap_err();
            assert_eq!(
                refused,
                HarnessError::from(RefusalBacktestProfile::RunEventsNotBuilt { word, door })
            );
            assert_eq!(
                refused.message(),
                format!(
                    "error [profile.run.events.not_built]: run.events = \"{word}\" is not built yet \
                     for the {door} door: only run.events = \"simulator\" (absent = simulator) runs \
                     there. Remove the key or set it to \"simulator\""
                )
            );
        }
    }
}

/// `[run] engine`: absent is an event run, as before the key existed, and `vector` the vectorized kernel.
#[test]
fn engine_mode_reads_the_two_words() {
    assert_eq!(engine_mode(None).unwrap(), RunEngine::Events);
    assert_eq!(engine_mode(Some("events")).unwrap(), RunEngine::Events);
    assert_eq!(engine_mode(Some(" Vector ")).unwrap(), RunEngine::Vector);
    assert_eq!(RunEngine::default(), RunEngine::Events);
    assert_eq!(RunEngine::WORDS, ["events", "vector"]);
}

/// A typo never runs the events unasked: `core` is `run.events`' word, not this key's.
#[test]
fn an_unknown_engine_word_is_refused_by_name() {
    let refused = engine_mode(Some("core")).unwrap_err();
    let HarnessError::Validation(refusal) = &refused else {
        panic!("a refusal of the profile, got {refused:?}");
    };
    assert_eq!(refusal.id().word(), "profile.run.engine.unknown");
    assert_eq!(
        refusal.to_string(),
        "unknown run.engine \"core\" (want events | vector; absent = events, an event run on the engine \
         run.events names)"
    );
}

#[test]
fn the_doors_are_the_five_the_key_is_read_at() {
    assert_eq!(EventsDoor::WORDS, ["bars", "ticks", "walk_forward", "sweep", "permutation"]);
    assert_eq!(EventsEngine::WORDS, ["simulator", "core", "both"]);
}
