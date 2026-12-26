use super::*;

/// [`welcome_plane`] names a plane only when the `Welcome` names exactly ONE: a pre-split daemon (both
/// sentinels) and an unknown peer (neither) answer `None`, and so does a feature that merely CONTAINS a
/// sentinel: capability strings are compared whole, never by substring.
#[test]
fn a_welcome_names_a_plane_only_when_it_names_exactly_one() {
    let f = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let auth = crate::auth::FEATURE_AUTH;
    assert_eq!(welcome_plane(&f(&[BACKTEST_PLANE_SENTINEL, auth])), Some(Plane::Backtest));
    assert_eq!(welcome_plane(&f(&[DATA_PLANE_SENTINEL, auth])), Some(Plane::Data));
    // A pre-split daemon serves BOTH planes, so it is neither: a Write session there carries the store
    // verbs.
    assert_eq!(welcome_plane(&f(&[BACKTEST_PLANE_SENTINEL, DATA_PLANE_SENTINEL, auth])), None);
    assert_eq!(welcome_plane(&f(&[auth])), None);
    assert_eq!(welcome_plane(&[]), None);
    // Whole-string equality: a longer token that happens to start with a sentinel is not it.
    assert_eq!(welcome_plane(&f(&["backtest_v2", "load_bars_v2"])), None);
    assert_ne!(BACKTEST_PLANE_SENTINEL, DATA_PLANE_SENTINEL);
}

/// The tag is read off both shapes an externally-tagged enum encodes to, and off nothing else: a body
/// with no such shape is not a verb of any plane.
#[test]
fn a_frame_tag_is_the_outer_key_or_the_bare_string() {
    assert_eq!(frame_tag(br#""ListStrategies""#).as_deref(), Some("ListStrategies"));
    assert_eq!(frame_tag(br#"{"RunBacktest":"[data]"}"#).as_deref(), Some("RunBacktest"));
    assert_eq!(
        frame_tag(br#"{"RunParamscanProfile":{"profile_toml":"x","rank_by":null}}"#).as_deref(),
        Some("RunParamscanProfile")
    );
    // A wrapper's tag is the outer one: its inner verb is what `retired_verb` reads.
    assert_eq!(frame_tag(br#"{"Summarized":{"RunBacktest":"x"}}"#).as_deref(), Some("Summarized"));
    for not_a_tag in [&b"not json"[..], b"5", b"[]", b"{}", b"null", br#"{"a":1,"b":2}"#, b""] {
        assert_eq!(frame_tag(not_a_tag), None, "{}", String::from_utf8_lossy(not_a_tag));
    }
}

/// ⚠ **The refusal's decider.** A verb of the other plane is named whatever its payload, a verb of this
/// plane is not foreign, and neither the shared frames nor an unknown tag are on any roster: those stay
/// the undecodable refusal a newer peer has always been told.
#[test]
fn a_foreign_verb_is_the_other_planes_and_nothing_else() {
    assert_eq!(foreign_verb(br#"{"RunBacktest":"x"}"#, Plane::Data), Some("RunBacktest"));
    assert_eq!(foreign_verb(br#""ListStrategies""#, Plane::Data), Some("ListStrategies"));
    assert_eq!(foreign_verb(br#"{"RunBacktest":5}"#, Plane::Data), Some("RunBacktest"));
    assert_eq!(foreign_verb(br#"{"LoadBars":{}}"#, Plane::Backtest), Some("LoadBars"));
    assert_eq!(foreign_verb(br#""Inventory""#, Plane::Backtest), Some("Inventory"));

    assert_eq!(foreign_verb(br#"{"RunBacktest":"x"}"#, Plane::Backtest), None, "its own verb");
    assert_eq!(foreign_verb(br#"{"LoadBars":{}}"#, Plane::Data), None, "its own verb");
    for shared_or_unknown in
        [&br#""Ping""#[..], br#"{"Hello":{}}"#, br#"{"Auth":{}}"#, br#""Bogus""#]
    {
        assert_eq!(foreign_verb(shared_or_unknown, Plane::Data), None);
        assert_eq!(foreign_verb(shared_or_unknown, Plane::Backtest), None);
    }
}

/// A msgpack data-plane verb names itself by its CODE (`crate::wire_code`), and the backtest daemon names it all the
/// same: `{1: ...}` is `LoadBars`, a bare code a unit verb; a code is no backtest verb, nor a name a data one, and a
/// code on no roster (`0` is `Ping`, both daemons') is the undecodable refusal it always was.
#[test]
fn a_msgpack_data_verb_is_named_by_its_code() {
    // A whole frame is four reserved bytes, then the body; the map's key is the code itself.
    let coded = |code: u32| {
        let map = std::collections::BTreeMap::from([(code, serde_json::json!({"venue": 1}))]);
        crate::frame::encode_frame(crate::frame::BodyCodec::Msgpack, &map).expect("encodes")[4..]
            .to_vec()
    };
    assert_eq!(foreign_verb(&coded(1), Plane::Backtest), Some("LoadBars"));
    assert_eq!(foreign_verb(&coded(1), Plane::Data), None, "its own verb");
    assert_eq!(frame_tag(&coded(1)), None, "a code is no name");
    let bare =
        crate::frame::encode_frame(crate::frame::BodyCodec::Msgpack, &19_u32).expect("encodes");
    assert_eq!(foreign_verb(&bare[4..], Plane::Backtest), Some("Inventory"), "a bare code");
    for code in [0, 68, 999] {
        assert_eq!(foreign_verb(&coded(code), Plane::Backtest), None, "{code}");
    }
}

/// The two rosters are disjoint, or a verb would be refused by both daemons; and a retired verb is on neither.
#[test]
fn no_verb_is_on_both_planes() {
    for verb in Plane::Backtest.verbs() {
        assert!(!Plane::Data.verbs().contains(verb), "{verb} is on both planes");
    }
    for verb in RETIRED_BACKTEST_VERBS {
        let on = |plane: Plane| plane.verbs().contains(verb);
        assert!(!on(Plane::Backtest) && !on(Plane::Data), "{verb} is retired yet on a roster");
    }
}

/// ⚠ **The retired-verb refusal's decider** (the research-cloud plan's row 5.4): a retired verb is named bare, inside
/// `Summarized`, inside `Fresh` around `Summarized`, in either codec; a live verb, a wrapper around one, an unknown
/// tag and a body with no tag are not.
#[test]
fn a_retired_verb_is_named_bare_or_wrapped() {
    assert_eq!(retired_verb(br#"{"RunSlice":{"spec":{"Rhai":"x"}}}"#), Some("RunSlice"));
    assert_eq!(retired_verb(br#"{"ReadPoint":{"run":"a","point":1}}"#), Some("ReadPoint"));
    assert_eq!(
        retired_verb(br#"{"Summarized":{"RunParamscan":{"paramscan":{"axes":[]}}}}"#),
        Some("RunParamscan")
    );
    assert_eq!(
        retired_verb(br#"{"Fresh":{"Summarized":{"RunWalkforward":{}}}}"#),
        Some("RunWalkforward")
    );
    // A whole frame is four reserved bytes, then the body.
    let frame = crate::frame::encode_frame(
        crate::frame::BodyCodec::Msgpack,
        &serde_json::json!({"Summarized": {"RunSlice": {"params": null}}}),
    )
    .expect("encodes");
    assert_eq!(retired_verb(&frame[4..]), Some("RunSlice"), "a msgpack body");
    for live in [
        &br#"{"RunBacktest":"x"}"#[..],
        br#"{"Summarized":{"RunBacktest":"x"}}"#,
        br#""Ping""#,
        br#""Bogus""#,
        b"not json",
    ] {
        assert_eq!(retired_verb(live), None, "{}", String::from_utf8_lossy(live));
    }
    let text = retired_verb_message("RunSlice");
    assert!(
        text.starts_with("RunSlice is retired") && text.contains("Update the desktop"),
        "{text}"
    );
}

/// The refusal's exact sentence, both ways. The bytes each daemon really answers are frozen in
/// `fixtures/datahub_wire/` and read by the daemons' own suites; this is the text at its source.
#[test]
fn the_refusal_names_the_verb_the_command_and_the_key() {
    assert_eq!(
        wrong_plane_message("RunBacktest", Plane::Data, Plane::Backtest),
        "RunBacktest is a Backtest-plane verb and this is the Data daemon — it is served by \
         `vike-backend backtesthub --addr`. Point the client at that daemon \
         (config.backtest_addr); this connection stays open and every Data-plane verb still works \
         on it."
    );
    assert_eq!(
        wrong_plane_message("LoadBars", Plane::Backtest, Plane::Data),
        "LoadBars is a Data-plane verb and this is the Backtest daemon — it is served by \
         `vike-backend datahub`. Point the client at that daemon (config.datahub_addr); this \
         connection stays open and every Backtest-plane verb still works on it."
    );
}
