use std::sync::Arc;

use super::*;
use crate::lease_names::{LeaseIn, LeaseOut, LeaseState};
use crate::order_sessions_table::OrderSessions;
use crate::orders::client_id::with_order_lease_naming;

/// The enum as the derive writes it: no `alias`, no `skip`, which is what every journal, wire and lease carries.
#[derive(serde::Serialize)]
enum Written {
    Cash,
    Cross,
    Isolated,
}

fn written(mode: MarginMode) -> Written {
    match mode {
        MarginMode::Cash => Written::Cash,
        MarginMode::Cross => Written::Cross,
        MarginMode::Isolated => Written::Isolated,
    }
}

fn read(text: &str) -> Result<MarginMode, serde_json::Error> {
    serde_json::from_str(&format!("{text:?}"))
}

/// The word is the variant's name: the one spelling a profile, a report, a roster, the journal and the wire share.
#[test]
fn each_word_is_its_variants_name() {
    for mode in MarginMode::ALL {
        assert_eq!(mode.word(), format!("{mode:?}"));
    }
    assert_eq!(MarginMode::WORDS, ["Cash", "Cross", "Isolated"]);
}

/// The serde reads the variant's name and nothing else: a lower-case word is no spelling of it (an `alias` would
/// read it, and would shift the lease's places: the next test), and a word that is no mode is never the default.
#[test]
fn the_serde_reads_the_variant_names_only() {
    for mode in MarginMode::ALL {
        assert_eq!(read(mode.word()).unwrap(), mode);
        assert!(read(&mode.word().to_ascii_lowercase()).is_err(), "{}", mode.word());
    }
    for word in ["spot", "CASH", "cRoSs", " Cash", "Cash ", ""] {
        assert!(read(word).is_err(), "{word:?}");
    }
}

/// What the enum WRITES is what it wrote: the derive with no `alias` gives the same JSON and the same
/// msgpack, and the JSON is the variant's name.
#[test]
fn what_it_writes_does_not_change() {
    for mode in MarginMode::ALL {
        assert_eq!(
            serde_json::to_string(&mode).unwrap(),
            serde_json::to_string(&written(mode)).unwrap()
        );
        let bytes = rmp_serde::to_vec(&mode).unwrap();
        assert_eq!(bytes, rmp_serde::to_vec(&written(mode)).unwrap());
        assert_eq!(rmp_serde::from_slice::<MarginMode>(&bytes).unwrap(), mode);
    }
    assert_eq!(serde_json::to_string(&MarginMode::Cash).unwrap(), r#""Cash""#);
}

/// ⚠ **A trade lease carries each mode as its declaration index and reads it back as the same mode** (`OrderRequest`'s
/// and the symbol properties' `margin_mode` ride it): Cash 0, Cross 1, Isolated 2, in JSON and msgpack. A
/// `#[serde(alias)]` on a variant adds an entry to the derive's variant list the reader indexes, so the writer's place
/// 1 would read as `Cash` and place 2 as `Cross`, with nothing else failing.
#[test]
fn a_trade_lease_carries_each_mode_as_its_declaration_index() {
    let sessions = Arc::new(OrderSessions::new());
    let mut writer = Some(LeaseState::Out(Box::<LeaseOut>::default()));
    let mut reader = Some(LeaseState::In(Box::<LeaseIn>::default()));
    let places = [(MarginMode::Cash, 0), (MarginMode::Cross, 1), (MarginMode::Isolated, 2)];
    assert_eq!(places.map(|(mode, _)| mode), MarginMode::ALL, "every mode, in declaration order");
    for (mode, place) in places {
        let coded = with_order_lease_naming(&sessions, &mut writer, || serde_json::to_value(mode))
            .expect("encodes");
        assert_eq!(coded, serde_json::json!(place), "{mode:?}");
        let read: MarginMode =
            with_order_lease_naming(&sessions, &mut reader, || serde_json::from_value(coded))
                .expect("decodes");
        assert_eq!(read, mode, "JSON place {place}");
        let packed =
            with_order_lease_naming(&sessions, &mut writer, || rmp_serde::to_vec_named(&mode))
                .expect("packs");
        let unpacked: MarginMode =
            with_order_lease_naming(&sessions, &mut reader, || rmp_serde::from_slice(&packed))
                .expect("unpacks");
        assert_eq!(unpacked, mode, "msgpack place {place}");
    }
    let past_the_last = with_order_lease_naming(&sessions, &mut reader, || {
        serde_json::from_value::<MarginMode>(serde_json::json!(3))
    });
    assert!(past_the_last.is_err(), "a place this build does not declare is refused");
}
