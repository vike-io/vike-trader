//! `error_enum!` on a sample vocabulary: the text renders the fields, the template is the literal,
//! the param names are the fields in declared order, the ids are the declared words (unique, read back exactly) and `ALL` is every variant; the one
//! renderer's form; and the carrier: `carried()`, the `carries` marker and the one-id rule at any depth.
//! Free text's `.into()` is `vike_utility::errors`' own (`crates/vike-utility/src/errors_tests.rs`).

use vike_utility::errors::{CarriedRefusal, Declared, render_refusal, render_refusal_or_text};

crate::error_enum! {
    /// A sample vocabulary: fields in another order than the text names them, a `Debug` hole, an
    /// escaped brace and a unit variant.
    #[derive(Debug, Clone, PartialEq)]
    pub enum SampleRefusal with ids SampleRefusalId {
        /// Two holes, named in the text's order, not the fields'.
        StepShorterThanTest { test: u32, step: u32 }
            => "sample.walkforward.step_shorter_than_test":
               "walkforward step {step} is shorter than its test window {test}",
        UnknownWord { word: String }
            => "sample.unknown_word": "unknown word {word:?} (want {{a | b}})",
        Empty => "sample.empty": "the profile is empty",
    }
}

/// One refusal of every variant, in declaration order.
fn one_of_each() -> [SampleRefusal; 3] {
    [
        SampleRefusal::StepShorterThanTest { test: 5, step: 2 },
        SampleRefusal::UnknownWord { word: "c".to_string() },
        SampleRefusal::Empty,
    ]
}

#[test]
fn display_renders_the_fields_into_the_holes() {
    let texts = one_of_each().map(|refusal| refusal.to_string());
    assert_eq!(
        texts,
        [
            "walkforward step 2 is shorter than its test window 5",
            "unknown word \"c\" (want {a | b})",
            "the profile is empty",
        ]
    );
}

#[test]
fn the_template_is_the_literal_itself() {
    let templates = one_of_each().map(|refusal| refusal.template());
    assert_eq!(
        templates,
        [
            "walkforward step {step} is shorter than its test window {test}",
            "unknown word {word:?} (want {{a | b}})",
            "the profile is empty",
        ]
    );
    for refusal in one_of_each() {
        assert_eq!(refusal.template(), refusal.id().template(), "{refusal:?}");
    }
}

/// The param names are the fields in declared order, not the text's (`error_code()`'s positional order).
#[test]
fn the_params_are_the_fields_in_declared_order() {
    let want: [&[&str]; 3] = [&["test", "step"], &["word"], &[]];
    assert_eq!(SampleRefusalId::ALL.map(SampleRefusalId::params), want);
}

/// The ids are the words the declaration sets, byte for byte, one per variant in declaration order,
/// none twice; `ALL` is complete because every variant's id is in it at its own place.
#[test]
fn the_ids_are_the_declared_words_unique_and_all_is_complete() {
    assert_eq!(
        SampleRefusalId::WORDS,
        ["sample.walkforward.step_shorter_than_test", "sample.unknown_word", "sample.empty"]
    );
    assert_eq!(one_of_each().map(|refusal| refusal.id()), SampleRefusalId::ALL);
    let mut words = SampleRefusalId::WORDS.to_vec();
    words.sort_unstable();
    words.dedup();
    assert_eq!(words.len(), SampleRefusalId::ALL.len(), "an id is listed twice");
    for id in SampleRefusalId::ALL {
        assert_eq!(SampleRefusalId::from_word(id.word()), Some(id));
    }
    assert_eq!(SampleRefusalId::from_word("sample.no_such_refusal"), None);
    assert_eq!(SampleRefusalId::parse("SAMPLE.EMPTY"), Some(SampleRefusalId::Empty));
}

#[test]
fn a_refusal_renders_for_a_person_as_its_id_then_its_text() {
    let refusal = SampleRefusal::StepShorterThanTest { test: 5, step: 2 };
    assert_eq!(
        render_refusal(refusal.id().word(), &refusal),
        "error [sample.walkforward.step_shorter_than_test]: walkforward step 2 is shorter than its test window 5"
    );
    assert_eq!(refusal.rendered(), render_refusal(refusal.id().word(), &refusal));
    assert_eq!(refusal.to_string(), "walkforward step 2 is shorter than its test window 5");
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

crate::error_enum! {
    /// A private vocabulary only ever displayed: the members it never names stay quiet under
    /// `clippy -D warnings` in this crate's own expansion too, where rustc does not drop the lint
    /// (`crates/vike-errors/tests/error_enum_private.rs` is another crate's expansion).
    #[derive(Debug)]
    enum DisplayedOnly with ids DisplayedOnlyId {
        Empty => "displayed.empty": "nothing to show",
        Forwarded { why: CarriedRefusal } => carries why, "displayed.forwarded": "{why}",
    }
}

#[test]
fn a_private_refusal_used_only_through_display_renders() {
    assert_eq!(DisplayedOnly::Empty.to_string(), "nothing to show");
    assert_eq!(DisplayedOnly::Forwarded { why: "no pair".into() }.to_string(), "no pair");
}

crate::error_enum! {
    /// Carriers over [`SampleRefusal`] and over a carried value, and one variant left unmarked.
    #[derive(Debug, Clone, PartialEq)]
    pub enum CarrierRefusal with ids CarrierRefusalId {
        /// Forwards a refusal enum held in place.
        Sample { step: u32, inner: SampleRefusal } => carries inner,
            "carrier.sample": "step {step}: {inner}",
        /// Forwards a refusal that crossed a seam: an id, or free text.
        Carried { why: CarriedRefusal } => carries why, "carrier.carried": "cannot admit: {why}",
        /// Holds another sentence UNMARKED: its own id is the news.
        Detail { why: CarriedRefusal } => "carrier.detail": "held: {why}",
    }
}

crate::error_enum! {
    /// A carrier of a carrier: the depth case.
    #[derive(Debug, Clone, PartialEq)]
    pub enum OuterRefusal with ids OuterRefusalId {
        Forwarded { inner: CarrierRefusal } => carries inner, "outer.forwarded": "outer: {inner}",
        /// A carried refusal boxed (a variant of a recursive enum holds its own enum so).
        Boxed { inner: Box<CarrierRefusal> } => carries inner, "outer.boxed": "boxed: {inner}",
    }
}

#[test]
fn a_boxed_carrier_shows_the_id_it_boxes() {
    let inner = SampleRefusal::StepShorterThanTest { test: 5, step: 2 };
    let boxed = OuterRefusal::Boxed { inner: Box::new(CarrierRefusal::Sample { step: 3, inner }) };
    assert_eq!(boxed.shown_id(), "sample.walkforward.step_shorter_than_test");
    assert_eq!(boxed.id(), OuterRefusalId::Boxed);
}

/// The one-id rule: `shown` holds exactly one `error [`, and it names `id`.
fn assert_one_id(shown: &str, id: &str) {
    assert_eq!(shown.matches("error [").count(), 1, "ONE id: {shown}");
    assert!(shown.starts_with(&format!("error [{id}]: ")), "{id}: {shown}");
}

#[test]
fn carried_keeps_the_id_and_the_bare_text() {
    let refusal = SampleRefusal::StepShorterThanTest { test: 5, step: 2 };
    let carried = refusal.carried();
    assert_eq!(carried.declared_id(), Some("sample.walkforward.step_shorter_than_test"));
    assert_eq!(carried.to_string(), refusal.to_string());
    assert_eq!(carried.rendered(), refusal.rendered());
    assert_eq!(refusal.declared_id(), Some(refusal.shown_id()));
    assert_eq!(refusal.shown_id(), refusal.id().word());
}

#[test]
fn a_carrier_shows_the_carried_id_else_its_own() {
    let inner = SampleRefusal::StepShorterThanTest { test: 5, step: 2 };
    let held = CarrierRefusal::Sample { step: 3, inner: inner.clone() };
    assert_eq!(held.id(), CarrierRefusalId::Sample, "`id()` stays the variant's own");
    assert_eq!(held.shown_id(), "sample.walkforward.step_shorter_than_test");
    assert_eq!(
        held.rendered(),
        "error [sample.walkforward.step_shorter_than_test]: step 3: walkforward step 2 is shorter \
         than its test window 5"
    );
    assert_eq!(held.carried().declared_id(), Some("sample.walkforward.step_shorter_than_test"));
    let crossed = CarrierRefusal::Carried { why: inner.carried() };
    assert_eq!(crossed.shown_id(), "sample.walkforward.step_shorter_than_test");
    // A carried value with no id shows its carrier's id; nothing invents one.
    let free = CarrierRefusal::Carried { why: "no such symbol".into() };
    assert_eq!(free.shown_id(), "carrier.carried");
    assert_eq!(free.rendered(), "error [carrier.carried]: cannot admit: no such symbol");
    // The marker is opt-in: an unmarked variant shows its own id whatever it holds.
    let detail = CarrierRefusal::Detail { why: inner.carried() };
    assert_eq!(detail.shown_id(), "carrier.detail");
}

/// However many seams and carriers a refusal crosses, the person reads its innermost id, once.
#[test]
fn a_refusal_carried_then_wrapped_shows_exactly_one_id() {
    let inner = SampleRefusal::UnknownWord { word: "c".to_string() };
    assert_one_id(
        &CarrierRefusal::Sample { step: 1, inner: inner.clone() }.rendered(),
        "sample.unknown_word",
    );
    assert_one_id(
        &CarrierRefusal::Carried { why: inner.carried() }.rendered(),
        "sample.unknown_word",
    );
    let twice = OuterRefusal::Forwarded {
        inner: CarrierRefusal::Carried { why: CarrierRefusal::Sample { step: 1, inner }.carried() },
    };
    assert_one_id(&twice.rendered(), "sample.unknown_word");
    assert_one_id(&twice.carried().rendered(), "sample.unknown_word");
    assert_eq!(twice.to_string(), "outer: cannot admit: step 1: unknown word \"c\" (want {a | b})");
    let free = OuterRefusal::Forwarded { inner: CarrierRefusal::Carried { why: "x".into() } };
    assert_one_id(&free.rendered(), "carrier.carried");
}

/// A rendered text handed into a carrier would show its id twice once the carrier is rendered: every
/// debug build refuses it at the door.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "a carried refusal holds the BARE text")]
fn a_rendered_text_cannot_enter_a_carrier() {
    let _ = CarriedRefusal::from(SampleRefusal::Empty.rendered());
}

crate::error_enum! {
    /// The `outcome` column: one variant of each word a call may DO, beside an unmarked one, and the marker after a
    /// `carries` one.
    #[derive(Debug, Clone, PartialEq)]
    pub enum OutcomeRefusal with ids OutcomeRefusalId {
        Busy => outcome NotNow, "outcome.busy": "busy",
        Unsent => outcome NotSent, "outcome.unsent": "not sent",
        Lost => outcome OutcomeUnknown, "outcome.lost": "lost",
        No => "outcome.no": "no",
        Forwarded { why: CarriedRefusal } => carries why, outcome NotNow,
            "outcome.forwarded": "forwarded: {why}",
    }
}

/// **The outcome is declared once, beside the id**: each marked id reads its word back, an unmarked one is a final
/// `Refused`, and the marker sits after a `carries` one.
#[test]
fn each_id_reads_back_the_outcome_its_table_declares() {
    use vike_utility::errors::FailureOutcome;
    let each = [
        OutcomeRefusal::Busy,
        OutcomeRefusal::Unsent,
        OutcomeRefusal::Lost,
        OutcomeRefusal::No,
        OutcomeRefusal::Forwarded { why: "x".into() },
    ];
    let ids: Vec<_> = each.iter().map(OutcomeRefusal::id).collect();
    assert_eq!(ids, OutcomeRefusalId::ALL, "one refusal of every variant");
    let outcomes: Vec<_> = ids.iter().map(|id| id.failure_outcome()).collect();
    assert_eq!(
        outcomes,
        [
            FailureOutcome::NotNow,
            FailureOutcome::NotSent,
            FailureOutcome::OutcomeUnknown,
            FailureOutcome::Refused,
            FailureOutcome::NotNow,
        ]
    );
    let read_back =
        OutcomeRefusalId::from_word("outcome.busy").map(OutcomeRefusalId::failure_outcome);
    assert_eq!(read_back, Some(FailureOutcome::NotNow));
    assert_eq!(SampleRefusalId::Empty.failure_outcome(), FailureOutcome::Refused);
    assert_eq!(each[4].rendered(), "error [outcome.forwarded]: forwarded: x");
}

/// A const a hole names: in scope for `format!`, no param for the renderer.
const GATE_HINT: &str = "see the docs";

/// A field type whose `Display` and `Debug` differ, as a typed id's do.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag(u32);

impl core::fmt::Display for Tag {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "tag-{}", self.0)
    }
}

crate::error_enum! {
    /// The gate's cases: a variant whose code renders back to its text, and one of each way it cannot.
    #[derive(Debug, Clone, PartialEq)]
    pub enum GateRefusal with ids GateRefusalId {
        Figures { price: f64, qty: u64, mask: u32, day: u8 } => "gate.figures":
            "price {price:.2} qty {qty} mask {mask:x} day {day:02}",
        Tagged { tag: Tag, venue_words: String } => "gate.tagged": "{tag}: {venue_words:?}",
        TagDebug { tag: Tag } => "gate.tag_debug": "tag {tag:?}",
        DebugOnly { limit: Option<u32> } => "gate.debug_only": "limit {limit:?}",
        ConstHole { why: String } => "gate.const_hole": "{why}; {GATE_HINT}",
        Aligned { name: String } => "gate.aligned": "[{name:>8}]",
        Narrow { ratio: f32 } => "gate.narrow": "ratio {ratio}",
        Wraps { inner: Box<GateRefusal> } => "gate.wraps": "wrapped: {inner}",
    }
}

/// **The gate passes a value whose code alone renders back to its text**: figures under every spec the renderer
/// writes, a typed field's `Display`, text under `?`, a carried refusal's own words at any depth, a carried value
/// that crossed a seam as text, and a unit variant.
#[test]
fn the_gate_passes_an_error_that_renders_back_to_its_text() {
    let passes = [
        GateRefusal::Figures { price: 1.005, qty: 3, mask: 255, day: 7 },
        GateRefusal::Tagged { tag: Tag(7), venue_words: "post \"only\"\n".into() },
        GateRefusal::Wraps {
            inner: Box::new(GateRefusal::Tagged { tag: Tag(1), venue_words: "x".into() }),
        },
    ];
    for refusal in &passes {
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal}");
    }
    let carriers = [
        CarrierRefusal::Sample { step: 3, inner: SampleRefusal::UnknownWord { word: "c".into() } },
        CarrierRefusal::Carried { why: "no such symbol".into() },
        CarrierRefusal::Carried { why: SampleRefusal::Empty.carried() },
    ];
    for refusal in &carriers {
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal}");
    }
    let deep = OuterRefusal::Forwarded {
        inner: CarrierRefusal::Sample {
            step: 1,
            inner: SampleRefusal::StepShorterThanTest { test: 5, step: 2 },
        },
    };
    assert_eq!(deep.checked_error(), Some(deep.error_code()));
    for refusal in one_of_each() {
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal}");
    }
    // the trait answers as the method, through a box
    let boxed: Box<dyn crate::ErrorEnum> = Box::new(SampleRefusal::Empty);
    assert_eq!(crate::ErrorEnum::checked_error(&boxed), Some(SampleRefusal::Empty.error_code()));
}

/// **The gate keeps the text of a value it cannot render back**, one of each way: a typed field under `?` (its param
/// is its `Display`), a `Debug`-only field, a hole that names a const, a spec the renderer does not write, an `f32`
/// (it travels as an `f64`), and a carried refusal that does not render.
#[test]
fn the_gate_keeps_the_text_of_an_error_that_does_not_render_back() {
    let fails = [
        GateRefusal::TagDebug { tag: Tag(7) },
        GateRefusal::DebugOnly { limit: Some(3) },
        GateRefusal::DebugOnly { limit: None },
        GateRefusal::ConstHole { why: "x".into() },
        GateRefusal::Aligned { name: "ab".into() },
        GateRefusal::Narrow { ratio: 0.1 },
        GateRefusal::Wraps { inner: Box::new(GateRefusal::Narrow { ratio: 0.1 }) },
    ];
    for refusal in &fails {
        assert_eq!(refusal.checked_error(), None, "{refusal}");
    }
    assert_eq!(GateRefusal::ConstHole { why: "x".into() }.to_string(), "x; see the docs");
}

crate::error_enum! {
    /// The `#[retired]` marker, first after `=>` and before the other markers, and the float positions.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RetiredRefusal with ids RetiredRefusalId {
        Kept { price: f64, label: String, size: crate::TrimmedFloat } => "retired.kept": "{price} {label} {size}",
        Gone { why: CarriedRefusal } => #[retired] carries why, outcome NotNow, "retired.gone": "gone: {why}",
        Plain => #[retired] "retired.plain": "plain",
        Narrow { ratio: f32, count: u8 } => "retired.narrow": "{ratio} {count}",
    }
}

/// **A retired id says so beside its id, and a variant's float params are its float positions**: `retired()` reads
/// the marker (alone, or before `carries` and `outcome`), and `float_positions()` sets bit `n` for each `f64`, `f32`
/// and `TrimmedFloat` param.
#[test]
fn a_retired_id_and_the_float_positions_read_back_from_the_table() {
    let retired: Vec<_> = RetiredRefusalId::ALL.iter().map(|id| id.retired()).collect();
    assert_eq!(retired, [false, true, true, false]);
    let floats: Vec<_> = RetiredRefusalId::ALL.iter().map(|id| id.float_positions()).collect();
    assert_eq!(floats, [0b101, 0, 0, 0b01]);
    assert_eq!(
        RetiredRefusalId::Gone.failure_outcome(),
        vike_utility::errors::FailureOutcome::NotNow
    );
    let gone = RetiredRefusal::Gone { why: "x".into() };
    assert_eq!(gone.to_string(), "gone: x");
    let _ = (RetiredRefusal::Plain, RetiredRefusal::Narrow { ratio: 1.0, count: 1 });
    let _ =
        RetiredRefusal::Kept { price: 1.0, label: String::new(), size: crate::TrimmedFloat(1.0) };
}
