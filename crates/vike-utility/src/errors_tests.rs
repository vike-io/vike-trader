//! The one renderer's form and the carrier of free text. `error_enum!` and its carriers are tested where it lives
//! (`crates/vike-errors/src/error_enum_tests.rs`).

use crate::errors::{CarriedRefusal, Declared, render_refusal, render_refusal_or_text};

#[test]
fn a_refusal_renders_for_a_person_as_its_id_then_its_text() {
    assert_eq!(
        render_refusal("hub.access_denied", "access denied"),
        "error [hub.access_denied]: access denied"
    );
    // An optional id: rendered when present, the bare text when not.
    assert_eq!(
        render_refusal_or_text(Some("order.venue.rejected"), "too small"),
        "error [order.venue.rejected]: too small"
    );
    assert_eq!(render_refusal_or_text(None, "too small"), "too small");
}

#[test]
fn free_text_converts_with_no_id_and_renders_bare() {
    let from_str = CarriedRefusal::from("the venue said no");
    let from_string: CarriedRefusal = "the venue said no".to_string().into();
    assert_eq!(from_str, from_string);
    assert_eq!(from_str, CarriedRefusal::new(None, "the venue said no".to_string()));
    assert_eq!(from_str.declared_id(), None);
    assert_eq!(from_str.to_string(), "the venue said no");
    assert_eq!(from_str.rendered(), "the venue said no");
    // `?` on a `Result<_, String>` converts by itself.
    fn answered(read: Result<u32, String>) -> Result<u32, CarriedRefusal> {
        Ok(read? + 1)
    }
    assert_eq!(answered(Err("no pair".to_string())), Err(CarriedRefusal::from("no pair")));
}

/// A rendered text handed into a carrier would show its id twice once the carrier is rendered: every
/// debug build refuses it at the door.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a carried refusal holds the BARE text")]
fn a_rendered_text_cannot_enter_a_carrier() {
    let _ = CarriedRefusal::from(render_refusal("sample.empty", "the profile is empty"));
}
