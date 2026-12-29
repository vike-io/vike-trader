//! `render_template`: a template filled from typed params reads as the refusal's own `Display` would, for every spec
//! the workspace's templates use; anything it cannot write is `None`, never a guess.

use crate::ParamValue::{Float, Int, Uint};
use crate::code_serde::Bare;
use crate::render_template;
use crate::{ErrorCode, ErrorId, ParamValue};

crate::error_enum! {
    /// The specs the workspace's templates use, one variant each, and an escaped brace.
    #[derive(Debug)]
    enum SpecRefusal with ids SpecRefusalId {
        Plain { count: u32, venue: String, word: String }
            => "spec.plain": "{count} on {venue}: {word:?} (want {{a | b}})",
        Places { price: f64, step: f64 } => "spec.places": "price {price:.2} is off the {step} grid ({price:?})",
        Padded { hour: u8, minute: u8, mask: u64 } => "spec.padded": "at {hour:02}:{minute:02}, mask {mask:x}",
        Signed { delta: i64 } => "spec.signed": "moved {delta}",
        Figure { projected: f64, cap: f64 } => "spec.figure": "projected {projected:.2} > cap {cap:.0}",
    }
}

/// Each variant's text, and the same text rendered from its template with its fields as params, in field order.
#[test]
fn a_template_filled_from_params_reads_as_the_refusals_display() {
    let cases = [
        (
            SpecRefusal::Plain { count: 3, venue: "binance".into(), word: "c\"d".into() },
            vec!["count", "venue", "word"],
            vec![Uint(3), ParamValue::text("binance"), ParamValue::text("c\"d")],
        ),
        (
            SpecRefusal::Places { price: 101.256, step: 0.5 },
            vec!["price", "step"],
            vec![Float(101.256), Float(0.5)],
        ),
        (
            SpecRefusal::Padded { hour: 9, minute: 5, mask: 255 },
            vec!["hour", "minute", "mask"],
            vec![Uint(9), Uint(5), Uint(255)],
        ),
        (SpecRefusal::Signed { delta: -4 }, vec!["delta"], vec![Int(-4)]),
    ];
    for (refusal, names, values) in cases {
        assert_eq!(
            render_template(refusal.template(), &names, &values).as_deref(),
            Some(refusal.to_string().as_str()),
            "{refusal:?}"
        );
    }
}

/// The names give each value its hole, whatever order the template names them in; a hole-less template needs none.
#[test]
fn a_value_fills_the_hole_its_name_names() {
    let names = ["test", "step"];
    let values = [Uint(5), Uint(2)];
    assert_eq!(
        render_template("step {step} is shorter than {test}", &names, &values).as_deref(),
        Some("step 2 is shorter than 5")
    );
    assert_eq!(
        render_template("the profile is empty", &[], &[]).as_deref(),
        Some("the profile is empty")
    );
}

/// What it cannot write is `None`: the caller then shows the text it holds.
#[test]
fn what_it_cannot_write_is_none() {
    let one = [Uint(1)];
    // A hole that names no param (an in-scope const such as `{ADD_A_ROW}`), or a param with no value.
    assert_eq!(render_template("see {ADD_A_ROW}", &["n"], &one), None);
    assert_eq!(render_template("{n} and {m}", &["n", "m"], &one), None);
    // An unpaired brace.
    assert_eq!(render_template("{n", &["n"], &one), None);
    assert_eq!(render_template("n}", &["n"], &one), None);
    // A spec it does not write, or one that is not its value's.
    assert_eq!(render_template("{n:>8}", &["n"], &one), None);
    assert_eq!(render_template("{n:.2}", &["n"], &one), None);
    assert_eq!(render_template("{v:?}", &["v"], &[ParamValue::Venue(3)]), None);
    assert_eq!(render_template("{t:x}", &["t"], &[ParamValue::text("a")]), None);
    // A carried error: its words are the table's, which this crate does not hold.
    let carried = ParamValue::error(ErrorCode::of(ErrorId(1), []));
    assert_eq!(render_template("{e}", &["e"], &[carried]), None);
}

/// A figure that is not finite travels as `Text` (`ParamValue::float`), and a `.N` hole writes it as Rust writes the
/// float there, so a refusal holding one still renders back to its text (the gate).
#[test]
fn a_figure_that_is_not_finite_fills_its_places_hole_as_rust_writes_it() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.0, 1e300] {
        let refusal = SpecRefusal::Figure { projected: value, cap: value };
        let code = refusal.checked_error().unwrap_or_else(|| panic!("{refusal} renders back"));
        assert_eq!(code.params(), [ParamValue::float(value), ParamValue::float(value)]);
    }
}

crate::error_enum! {
    /// Every way a field travels: a kind, a carried refusal (bare and boxed), a `Display`-only type and a
    /// `Debug`-only one.
    #[derive(Debug)]
    enum TravelRefusal with ids TravelRefusalId {
        Kinds { count: usize, delta: i32, price: f64, word: &'static str, name: String }
            => "travel.kinds": "{count} {delta} {price} {word} {name:?}",
        Carries { inner: SpecRefusal, boxed: Box<SpecRefusal> } => carries inner,
            "travel.carries": "{inner}; {boxed}",
        Shown { address: std::net::Ipv4Addr, limit: Option<f64> } => "travel.shown": "{address} {limit:?}",
        Empty => "travel.empty": "nothing",
    }
}

fn id_of(word: &str) -> crate::ErrorId {
    crate::ErrorId(vike_utility::fnv::fnv1a64(word.as_bytes()))
}

/// `error_code()`: the variant's own id's number and every field in declared order, each as its kind; a carried
/// refusal is an `Error` param holding its own code.
#[test]
fn a_refusal_travels_as_its_id_and_its_fields_in_order() {
    let kinds =
        TravelRefusal::Kinds { count: 3, delta: -2, price: 1.5, word: "w", name: "n".into() };
    assert_eq!(
        kinds.error_code(),
        ErrorCode::of(
            id_of("travel.kinds"),
            [Uint(3), Int(-2), Float(1.5), ParamValue::text("w"), ParamValue::text("n")],
        )
    );
    let names = ["count", "delta", "price", "word", "name"];
    assert_eq!(
        render_template(kinds.template(), &names, kinds.error_code().params()).as_deref(),
        Some(kinds.to_string().as_str())
    );
    let inner = || SpecRefusal::Signed { delta: 7 };
    let carrier = TravelRefusal::Carries { inner: inner(), boxed: Box::new(inner()) };
    let inner_code = ErrorCode::of(id_of("spec.signed"), [Int(7)]);
    assert_eq!(
        carrier.error_code(),
        ErrorCode::of(
            id_of("travel.carries"),
            [ParamValue::error(inner_code), ParamValue::error(inner_code)],
        )
    );
    assert_eq!(carrier.error_code().depth(), 2);
    let shown = TravelRefusal::Shown { address: std::net::Ipv4Addr::LOCALHOST, limit: Some(2.0) };
    assert_eq!(
        shown.error_code().params(),
        [ParamValue::text("127.0.0.1"), ParamValue::text("Some(2.0)")]
    );
    assert_eq!(TravelRefusal::Empty.error_code(), ErrorCode::of(id_of("travel.empty"), []));
}

/// The one wire shape: `{"id": <u64>, "params": [..]}`, each param a one-key object named by its kind, `params` left
/// out while empty; it reads back equal, a float bit for bit.
#[test]
fn an_error_code_has_one_serde_shape() {
    let code = ErrorCode::of(
        ErrorId(u64::MAX),
        [
            Int(-5),
            Uint(7),
            Float(1.5),
            ParamValue::Venue(1),
            ParamValue::text("t"),
            ParamValue::error(ErrorCode::of(ErrorId(1), [])),
        ],
    );
    let json = serde_json::to_string(&Bare(&code)).expect("writes");
    assert_eq!(
        json,
        r#"{"id":18446744073709551615,"params":[{"int":-5},{"uint":7},{"float":1.5},{"venue":1},{"text":"t"},{"error":{"id":1}}]}"#
    );
    assert_eq!(serde_json::from_str::<Bare<ErrorCode>>(&json).expect("reads").0, code);
    let typed = ErrorCode::of(
        ErrorId(2),
        [
            ParamValue::symbol("BTCUSDT"),
            ParamValue::account("bybit#DEMO"),
            ParamValue::mount("m1"),
            ParamValue::order("c-1"),
            ParamValue::Enum(crate::EnumCode(3, 1)),
        ],
    );
    let json = serde_json::to_string(&Bare(&typed)).expect("writes");
    assert_eq!(
        json,
        r#"{"id":2,"params":[{"symbol":"BTCUSDT"},{"account":"bybit#DEMO"},{"mount":"m1"},{"order":"c-1"},{"enum":[3,1]}]}"#
    );
    assert_eq!(serde_json::from_str::<Bare<ErrorCode>>(&json).expect("reads").0, typed);
    let bytes = rmp_serde::to_vec_named(&Bare(&typed)).expect("writes");
    assert_eq!(rmp_serde::from_slice::<Bare<ErrorCode>>(&bytes).expect("reads").0, typed);
    assert_eq!(both_bytes(&crate::KeptError::from(typed)), both_bytes(&typed));
    assert_eq!(ParamValue::float(f64::NAN), ParamValue::text("NaN"));
    assert_eq!(ParamValue::float(f64::INFINITY), ParamValue::text("inf"));
    assert_eq!(Float(f64::NAN), Float(f64::NAN), "bitwise: a value equals itself");
}

#[derive(Debug, serde::Deserialize)]
struct Carrier {
    #[serde(default, deserialize_with = "crate::error_or_none")]
    error: Option<Box<crate::ErrorCode>>,
    #[serde(default)]
    reason: String,
}

/// `error_or_none`: what this build cannot read is no error, and the frame and its text still read.
#[test]
fn an_error_this_build_cannot_read_is_none_and_the_frame_reads() {
    let read = |json: &str| serde_json::from_str::<Carrier>(json).expect("the frame reads");
    assert_eq!(read(r#"{"reason":"r"}"#).error, None);
    assert_eq!(read(r#"{"reason":"r","error":null}"#).error, None);
    let known = read(r#"{"reason":"r","error":{"id":7,"params":[{"uint":1}]}}"#);
    assert_eq!(known.error.map(|code| code.params().to_vec()), Some(vec![Uint(1)]));
    for unreadable in [
        r#"{"id":7,"params":[{"seventh":1}]}"#,
        r#"{"id":7,"params":[{"float":null}]}"#,
        r#"{"id":"seven"}"#,
    ] {
        let frame = read(&format!(r#"{{"reason":"r","error":{unreadable}}}"#));
        assert_eq!((frame.error, frame.reason.as_str()), (None, "r"), "{unreadable}");
    }
    let mut deep = r#"{"id":1}"#.to_string();
    for _ in 0..crate::MAX_ERROR_DEPTH {
        deep = format!(r#"{{"id":1,"params":[{{"error":{deep}}}]}}"#);
    }
    assert_eq!(read(&format!(r#"{{"error":{deep}}}"#)).error, None, "one past the deepest");
}

/// What one param slot costs: an `ErrorCode` holds `MAX_PARAMS` slots of 16 bytes inline, so it is 144 bytes, and one
/// slot more adds 16 bytes to every copy of it (`MAX_PARAMS`' doc). The list kind is an 8-byte handle like the others,
/// so neither size moved, and an `ErrorCode` still has no drop glue.
#[test]
fn an_error_code_is_its_inline_slots() {
    assert_eq!(size_of::<crate::ListId>(), 8);
    assert_eq!(size_of::<ParamValue>(), 16);
    assert_eq!(size_of::<ErrorCode>(), 144);
    assert!(!core::mem::needs_drop::<ParamValue>());
    assert!(!core::mem::needs_drop::<ErrorCode>());
    // the producer (`from`) sits in the padding of an `ErrorCode` and costs a `KeptError` 8 bytes (32 before it)
    assert_eq!(size_of::<crate::KeptError>(), 40);
    assert_eq!(size_of::<Option<crate::Producer>>(), 1);
}

/// **A code's producer travels only once a relay stamps it**: an unstamped code writes the bytes it always did (JSON
/// and named msgpack pinned, positional msgpack equal to the struct before `from`), a stamped one adds `from` after
/// its params (written even when empty, so a positional reader finds `from` third), both read back equal, a
/// `KeptError` writes the same bytes as its code, the first stamp stands, and a producer a newer build added reads as
/// none.
#[test]
fn a_code_carries_its_producer_once_stamped() {
    use crate::{KeptError, Producer};
    let bare = ErrorCode::of(ErrorId(5), []);
    let one = ErrorCode::of(ErrorId(5), [Int(-1)]);
    assert_eq!(both_bytes(&bare), (r#"{"id":5}"#.into(), "81a2696405".into()));
    assert_eq!(both_bytes(&one).0, r#"{"id":5,"params":[{"int":-1}]}"#);
    #[derive(serde::Serialize)]
    struct Before {
        id: ErrorId,
        params: Vec<ParamValue>,
    }
    let before =
        rmp_serde::to_vec(&Before { id: ErrorId(5), params: vec![Int(-1)] }).expect("writes");
    assert_eq!(
        rmp_serde::to_vec(&Bare(&one)).expect("writes"),
        before,
        "positional bytes unchanged"
    );

    let stamped = bare.stamped(Producer::Gatewayhub);
    assert_eq!(stamped.producer(), Some(Producer::Gatewayhub));
    assert_eq!(
        stamped.stamped(Producer::Tradehub).producer(),
        Some(Producer::Gatewayhub),
        "the first stamp stands"
    );
    assert_ne!(stamped, bare, "the producer is part of the code's equality");
    let json = serde_json::to_string(&Bare(&stamped)).expect("writes");
    assert_eq!(json, r#"{"id":5,"params":[],"from":2}"#);
    assert_eq!(serde_json::from_str::<Bare<ErrorCode>>(&json).expect("reads").0, stamped);
    let positional = rmp_serde::to_vec(&Bare(&stamped)).expect("writes");
    assert_eq!(rmp_serde::from_slice::<Bare<ErrorCode>>(&positional).expect("reads").0, stamped);
    let named = rmp_serde::to_vec_named(&Bare(&stamped)).expect("writes");
    assert_eq!(rmp_serde::from_slice::<Bare<ErrorCode>>(&named).expect("reads").0, stamped);

    let kept = KeptError::from(stamped);
    assert_eq!(kept.producer(), Some(Producer::Gatewayhub));
    assert_eq!(serde_json::to_string(&Bare(&kept)).expect("writes"), json);
    assert_eq!(kept.code(), stamped);
    assert_eq!(serde_json::from_str::<Bare<KeptError>>(&json).expect("reads").0, kept);
    assert_eq!(
        serde_json::to_string(&Bare(&KeptError::from(bare))).expect("writes"),
        r#"{"id":5}"#
    );

    let Bare(newer) =
        serde_json::from_str::<Bare<ErrorCode>>(r#"{"id":5,"from":200}"#).expect("reads");
    assert_eq!(newer, bare, "an unknown producer reads as none");

    use core::hash::BuildHasher as _;
    let state = std::hash::RandomState::new();
    assert_eq!(state.hash_one(one), state.hash_one(ErrorCode::of(ErrorId(5), [Int(-1)])));
    assert_ne!(state.hash_one(stamped), state.hash_one(bare), "the producer is part of the hash");
    assert_ne!(state.hash_one(one), state.hash_one(bare), "and so are the params");
}

/// **The producers' codes are their places and their words are a vocabulary**: append-only, worded once taught.
#[test]
fn a_producer_is_worded_by_its_vocabulary() {
    use crate::{AsParam as _, EnumCode, PRODUCER_VOCABULARY, PRODUCERS, Producer, word_of};
    for (at, producer) in Producer::ALL.iter().enumerate() {
        assert_eq!(usize::from(producer.code()), at);
        assert_eq!(Producer::from_code(producer.code()), Some(*producer));
        assert_eq!(
            producer.as_param(),
            ParamValue::Enum(EnumCode(PRODUCER_VOCABULARY, producer.code().into()))
        );
        assert_eq!(
            word_of(PRODUCER_VOCABULARY, producer.code().into()).as_deref(),
            Some(producer.word())
        );
    }
    assert_eq!(PRODUCERS.word(6), None);
    let key = crate::HubKey::of_address_hash(Producer::Datahub, 9);
    assert_eq!((key.hub(), key.address()), (Some(Producer::Datahub), 9));
    assert_eq!(crate::HubKey::LOCAL.hub(), None);
}

crate::error_enum! {
    /// A list's sub-note items: an affix, a composite item, and one that does not render back (`{x:>8}`).
    #[derive(Debug)]
    enum NoteRefusal with ids NoteRefusalId {
        Row { row: u64 } => "note.row": "#{row}",
        Held { symbol: String, size: crate::TrimmedFloat } => "note.held": "{symbol} {size:#.8}",
        Padded { row: u64 } => "note.padded": "{row:>8}",
    }
}

crate::error_enum! {
    /// The two field types and the specs the typed runtime notes need, and the trap of `#.N` on a plain float.
    #[derive(Debug)]
    enum ShapeRefusal with ids ShapeRefusalId {
        Listed { orders: crate::List } => "shape.listed": "sent ({orders})",
        Places { prices: crate::List } => "shape.list_places": "at {prices:.2}",
        Moves { moves: crate::List } => "shape.list_signed": "moved {moves:+.2}",
        Trims { sizes: crate::List } => "shape.list_trims": "sizes {sizes:#.8}",
        Hex { masks: crate::List } => "shape.list_hex": "masks {masks:x}",
        Quoted { names: crate::List } => "shape.list_quoted": "names {names:?}",
        Signed { moved: f64, count: i64, seen: u64 }
            => "shape.signed": "absorbed {moved:+}, {count:+} of {seen:+}",
        SignedPlaces { moved: f64 } => "shape.signed_places": "moved {moved:+.2}",
        Trimmed { size: crate::TrimmedFloat } => "shape.trimmed": "holds {size:#.10}",
        PlainUnderTrim { size: f64 } => "shape.plain_under_trim": "holds {size:#.10}",
    }
}

/// **A `List` renders back at its edges**, each case with its exact words and `checked_error() == Some(error_code())`:
/// no item, one, exactly `MAX_LIST_ITEMS`, past them (33, 100: the first 32, then one `LIST_MORE`), the extreme
/// integers, floats under `{x}`, a figure that is not finite (it travels as text) under `{x}`, `.2`, `+.2` and `#.8`,
/// `TrimmedFloat` items, sub-note items, hex, quoted and non-ASCII text. A spec an item cannot take, or a sub-note
/// that does not render back, keeps the refusal's text (`None`).
#[test]
fn a_list_renders_back_at_its_edges() {
    use crate::{AsParam as _, LIST_MORE, List, MAX_LIST_ITEMS, TrimmedFloat};
    let renders = |refusal: ShapeRefusal, want: &str| {
        assert_eq!(refusal.to_string(), want);
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal}");
    };
    let ids = |n: usize| (0..n).map(|i| format!("c-{i}")).collect::<Vec<_>>();
    let first = ids(MAX_LIST_ITEMS).join(", ");
    renders(ShapeRefusal::Listed { orders: List::texts(ids(0)) }, "sent ()");
    renders(ShapeRefusal::Listed { orders: List::texts(ids(1)) }, "sent (c-0)");
    renders(
        ShapeRefusal::Listed { orders: List::texts(ids(MAX_LIST_ITEMS)) },
        &format!("sent ({first})"),
    );
    for past in [MAX_LIST_ITEMS + 1, 100] {
        let orders = List::texts(ids(past));
        renders(ShapeRefusal::Listed { orders }, &format!("sent ({first}, {LIST_MORE})"));
    }
    renders(
        ShapeRefusal::Listed { orders: List::of([i64::MIN, 0, i64::MAX]) },
        &format!("sent ({}, 0, {})", i64::MIN, i64::MAX),
    );
    renders(ShapeRefusal::Listed { orders: List::of([u64::MAX]) }, &format!("sent ({})", u64::MAX));
    renders(
        ShapeRefusal::Listed { orders: List::of([0.0, -0.0, 0.125, 1e300]) },
        &format!("sent (0, -0, 0.125, 1{})", "0".repeat(300)),
    );
    let not_finite = || List::of([f64::NAN, f64::INFINITY, f64::NEG_INFINITY]);
    renders(ShapeRefusal::Listed { orders: not_finite() }, "sent (NaN, inf, -inf)");
    renders(ShapeRefusal::Places { prices: not_finite() }, "at NaN, inf, -inf");
    renders(ShapeRefusal::Moves { moves: not_finite() }, "moved NaN, +inf, -inf");
    renders(ShapeRefusal::Trims { sizes: not_finite() }, "sizes NaN, inf, -inf");
    renders(ShapeRefusal::Places { prices: List::of([1.005, -2.0]) }, "at 1.00, -2.00");
    renders(ShapeRefusal::Moves { moves: List::of([0.0, 1.5]) }, "moved +0.00, +1.50");
    let sizes = List::of([TrimmedFloat(0.1 + 0.2), TrimmedFloat(100.0), TrimmedFloat(1e-11)]);
    renders(ShapeRefusal::Trims { sizes }, "sizes 0.3, 100, 0");
    renders(ShapeRefusal::Hex { masks: List::of([255u64, 16]) }, "masks ff, 10");
    renders(ShapeRefusal::Quoted { names: List::texts(["a\"b", "c"]) }, r#"names "a\"b", "c""#);
    renders(ShapeRefusal::Listed { orders: List::texts(["ü", "日本"]) }, "sent (ü, 日本)");
    let rows = List::of([NoteRefusal::Row { row: 7 }, NoteRefusal::Row { row: u64::MAX }]);
    renders(ShapeRefusal::Listed { orders: rows }, &format!("sent (#7, #{})", u64::MAX));
    let held = List::of([
        NoteRefusal::Held { symbol: "BTCUSDT".into(), size: TrimmedFloat(0.5) },
        NoteRefusal::Held { symbol: "ETHUSDT".into(), size: TrimmedFloat(-1.25) },
    ]);
    renders(ShapeRefusal::Listed { orders: held }, "sent (BTCUSDT 0.5, ETHUSDT -1.25)");

    // A spec an item cannot take, a sub-note that does not render back: the text stays, written spec-less.
    let kept = |refusal: ShapeRefusal, want: &str| {
        assert_eq!(refusal.to_string(), want);
        assert_eq!(refusal.checked_error(), None, "{refusal}");
    };
    kept(ShapeRefusal::Hex { masks: List::of([1.5]) }, "masks 1.5");
    kept(ShapeRefusal::Places { prices: List::of([NoteRefusal::Row { row: 7 }]) }, "at #7");
    kept(ShapeRefusal::Hex { masks: List::texts(["a"]) }, "masks a");
    let padded = List::of([NoteRefusal::Row { row: 1 }, NoteRefusal::Padded { row: 2 }]);
    kept(ShapeRefusal::Listed { orders: padded }, &format!("sent (#1, {:>8})", 2));

    // It travels as ONE param of the list kind, its items by their kind.
    let code = ShapeRefusal::Listed { orders: List::texts(["a", "b"]) }.error_code();
    let ab = [ParamValue::text("a"), ParamValue::text("b")];
    assert_eq!(code.params(), [ParamValue::list(&ab, false).expect("a list")]);
    assert_eq!(code.params()[0].list_items(), Some((ab.to_vec(), false)));
    assert_eq!(ParamValue::text("a").list_items(), None);
    let more = List::of(0..40u32).as_param();
    let (items, left_out) = more.list_items().expect("a list");
    assert_eq!((items.len(), left_out), (MAX_LIST_ITEMS, true));
    let code =
        ShapeRefusal::Listed { orders: List::of([NoteRefusal::Row { row: 7 }]) }.error_code();
    assert_eq!(code.depth(), 2, "a sub-note item counts as a carried error does");
}

/// The JSON and msgpack bytes of `code` (msgpack with field names, as every wire writes it).
fn both_bytes(code: &impl crate::CodeView) -> (String, String) {
    let json = serde_json::to_string(&Bare(code)).expect("writes");
    let msgpack = rmp_serde::to_vec_named(&Bare(code)).expect("writes");
    (json, msgpack.iter().map(|b| format!("{b:02x}")).collect())
}

/// **A list travels in one shape and a reader refuses its abuse**: `{"list": {"items": [..], "more": true}}`, `more`
/// left out while false, in JSON and msgpack (bytes pinned), read back equal, and a `KeptError` writes the same bytes;
/// a list of 33 items or holding a list is refused by `ParamValue::list` and by the serde reader, which
/// `error_or_none` reads as no error while the frame reads.
#[test]
fn a_list_travels_and_a_reader_refuses_its_abuse() {
    use crate::{KeptError, MAX_LIST_ITEMS};
    let note = |n: u64| ParamValue::error(ErrorCode::of(ErrorId(77), [Uint(n)]));
    let rows = ParamValue::list(&[note(7), note(9)], false).expect("a list");
    let code = ErrorCode::of(ErrorId(123), [Uint(3), rows]);
    let (json, msgpack) = both_bytes(&code);
    assert_eq!(
        json,
        r#"{"id":123,"params":[{"uint":3},{"list":{"items":[{"error":{"id":77,"params":[{"uint":7}]}},{"error":{"id":77,"params":[{"uint":9}]}}]}}]}"#,
        "`more` left out while false"
    );
    assert_eq!(serde_json::from_str::<Bare<ErrorCode>>(&json).expect("reads").0, code);
    assert_eq!(both_bytes(&KeptError::from(code)), (json, msgpack));

    let more = ErrorCode::of(ErrorId(1), [ParamValue::list(&[Uint(7)], true).expect("a list")]);
    let (json, msgpack) = both_bytes(&more);
    assert_eq!(json, r#"{"id":1,"params":[{"list":{"items":[{"uint":7}],"more":true}}]}"#);
    assert_eq!(
        msgpack, "82a2696401a6706172616d7391920682a56974656d7391920107a46d6f7265c3",
        "a kind is its code in msgpack (`param_wire`): `[6, {{items: [[1, 7]], more: true}}]`"
    );
    let bytes = rmp_serde::to_vec_named(&Bare(&more)).expect("writes");
    assert_eq!(rmp_serde::from_slice::<Bare<ErrorCode>>(&bytes).expect("reads").0, more);
    assert_eq!(serde_json::from_str::<Bare<ErrorCode>>(&json).expect("reads").0, more);
    assert_eq!(both_bytes(&KeptError::from(more)), (json, msgpack));

    // `ParamValue::list` refuses what no reader admits.
    assert!(ParamValue::list(&[Uint(1); MAX_LIST_ITEMS], true).is_some());
    assert_eq!(ParamValue::list(&[Uint(1); MAX_LIST_ITEMS + 1], false), None);
    let inner = ParamValue::list(&[Uint(1)], false).expect("a list");
    assert_eq!(ParamValue::list(&[inner], false), None, "one level only");

    // So does the serde reader: no error, and the frame and its text read, in both codecs.
    let items = |n: usize| serde_json::Value::Array(vec![serde_json::json!({"uint": 1}); n]);
    let error = |list: serde_json::Value| serde_json::json!({"id": 7, "params": [{"list": list}]});
    let frame = |list: serde_json::Value| serde_json::json!({"reason": "r", "error": error(list)});
    let fine = frame(serde_json::json!({"items": items(MAX_LIST_ITEMS), "more": true}));
    let abuses = [
        frame(serde_json::json!({"items": items(MAX_LIST_ITEMS + 1)})),
        frame(serde_json::json!({"items": [{"list": {"items": []}}]})),
    ];
    let read_json = |value: &serde_json::Value| {
        serde_json::from_value::<Carrier>(value.clone()).expect("the frame reads")
    };
    let read_msgpack = |value: &serde_json::Value| {
        let bytes = rmp_serde::to_vec_named(value).expect("writes");
        rmp_serde::from_slice::<Carrier>(&bytes).expect("the frame reads")
    };
    for read in [&read_json as &dyn Fn(&serde_json::Value) -> Carrier, &read_msgpack] {
        assert!(read(&fine).error.is_some(), "{fine}");
        for abuse in &abuses {
            let carrier = read(abuse);
            assert_eq!((carrier.error, carrier.reason.as_str()), (None, "r"), "{abuse}");
        }
    }
}

/// An error as a build before the list kind reads it: six kinds, through the same untagged `error_or_none` shape.
mod before_lists {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum ParamValue {
        Int(i64),
        Uint(u64),
        Float(f64),
        Venue(String),
        Text(String),
        Error(Box<ErrorCode>),
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    pub struct ErrorCode {
        pub id: u64,
        #[serde(default)]
        pub params: Vec<ParamValue>,
    }

    /// `crate::error_or_none` as that build has it.
    pub fn error_or_none<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<ErrorCode>, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum OnTheWire {
            Known(ErrorCode),
            Unknown(serde::de::IgnoredAny),
        }
        Ok(match Option::<OnTheWire>::deserialize(deserializer)? {
            Some(OnTheWire::Known(code)) => Some(code),
            _ => None,
        })
    }

    use serde::Deserialize as _;

    /// A frame with an error, its text beside it, and a field after it.
    #[derive(Debug, serde::Deserialize)]
    pub struct Frame {
        #[serde(default, deserialize_with = "error_or_none")]
        pub error: Option<ErrorCode>,
        pub reason: String,
        pub after: u64,
    }
}

/// **A build before the list kind drops an error that holds a list, and reads the frame**, in JSON and msgpack: the
/// error is `None` (its untagged reader meets an unknown kind), the text and the field after it read; an error with
/// no list still reads in its six kinds in JSON. In msgpack a kind is its code now (`param_wire`), which that build
/// cannot read: it drops every error there, and still reads the frame.
#[test]
fn an_old_reader_drops_a_list_error_and_reads_the_frame() {
    #[derive(serde::Serialize)]
    struct Frame {
        #[serde(with = "crate::code_serde")]
        error: ErrorCode,
        reason: &'static str,
        after: u64,
    }
    let listed = ParamValue::list(&[Uint(7), ParamValue::text("t")], true).expect("a list");
    let new = Frame { error: ErrorCode::of(ErrorId(5), [Uint(1), listed]), reason: "r", after: 9 };
    let plain = Frame { error: ErrorCode::of(ErrorId(5), [Uint(1)]), ..new };
    let json = |frame: &Frame| {
        serde_json::from_str::<before_lists::Frame>(&serde_json::to_string(frame).expect("writes"))
            .expect("the old build reads the frame")
    };
    let msgpack = |frame: &Frame| {
        rmp_serde::from_slice::<before_lists::Frame>(
            &rmp_serde::to_vec_named(frame).expect("writes"),
        )
        .expect("the old build reads the frame")
    };
    let one = before_lists::ErrorCode { id: 5, params: vec![before_lists::ParamValue::Uint(1)] };
    for (read, plain_reads) in
        [(&json as &dyn Fn(&Frame) -> before_lists::Frame, Some(one)), (&msgpack, None)]
    {
        let old = read(&new);
        assert_eq!((old.error, old.reason.as_str(), old.after), (None, "r", 9));
        let old = read(&plain);
        assert_eq!((old.error, old.reason.as_str(), old.after), (plain_reads, "r", 9));
    }
}

/// **A param's kind crosses msgpack as its pinned code** (`crate::param_wire`: `[code, value]`, a kind appended, never
/// moved) and JSON as the object named by it, byte for byte as before; this build reads both forms in both formats
/// (an older peer's named msgpack), and through `error_or_none`'s untagged reader too.
#[test]
fn a_param_kind_crosses_msgpack_as_its_code() {
    use crate::param_wire::KINDS;
    assert_eq!(
        KINDS,
        [
            "int", "uint", "float", "venue", "text", "error", "list", "symbol", "account", "mount",
            "order", "enum"
        ]
    );
    let params = [
        Int(-5),
        Uint(7),
        Float(1.5),
        ParamValue::Venue(1),
        ParamValue::text("t"),
        ParamValue::error(ErrorCode::of(ErrorId(1), [])),
        ParamValue::list(&[Uint(2)], false).expect("a list"),
        ParamValue::symbol("BTCUSDT"),
        ParamValue::account("bybit#DEMO"),
        ParamValue::mount("m1"),
        ParamValue::order("c-1"),
        ParamValue::Enum(crate::EnumCode(3, 1)),
    ];
    for (code, param) in params.iter().enumerate() {
        let tree: serde_json::Value =
            rmp_serde::from_slice(&rmp_serde::to_vec_named(param).expect("writes"))
                .expect("a tree");
        assert_eq!(tree[0], code, "{param:?}: {tree}");
        let named = serde_json::to_value(param).expect("json");
        assert_eq!(
            named.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()),
            Some(vec![KINDS[code].to_string()])
        );
        let older = rmp_serde::to_vec_named(&named).expect("an older peer's msgpack");
        assert_eq!(rmp_serde::from_slice::<ParamValue>(&older).expect("reads"), *param);
    }
    let code = ErrorCode::new(ErrorId(9), &params[..crate::MAX_PARAMS]).expect("eight params");
    let bytes = rmp_serde::to_vec_named(&Bare(&code)).expect("writes");
    assert_eq!(rmp_serde::from_slice::<Bare<ErrorCode>>(&bytes).expect("reads").0, code);
    #[derive(serde::Serialize)]
    struct Frame {
        #[serde(with = "crate::code_serde")]
        error: ErrorCode,
        reason: &'static str,
    }
    let frame = rmp_serde::to_vec_named(&Frame { error: code, reason: "r" }).expect("writes");
    let read = rmp_serde::from_slice::<Carrier>(&frame).expect("the frame reads");
    assert_eq!(read.error.as_deref(), Some(&code), "error_or_none reads the coded form");
    assert_eq!(both_bytes(&crate::KeptError::from(code)), both_bytes(&code));
}

/// `+` and `+.N` write Rust's sign at the edges: `+0`, `-0`, `NaN` with none, `+inf`, `-inf`, a 301-digit figure,
/// and the extreme integers.
#[test]
fn a_signed_hole_writes_rusts_sign_at_the_edges() {
    let big = format!("+1{}", "0".repeat(300));
    let cases = [
        (0.0, "+0"),
        (-0.0, "-0"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "+inf"),
        (f64::NEG_INFINITY, "-inf"),
        (1e300, big.as_str()),
        (-1.5, "-1.5"),
    ];
    for (moved, want) in cases {
        let refusal = ShapeRefusal::Signed { moved, count: 0, seen: 7 };
        assert_eq!(refusal.to_string(), format!("absorbed {want}, +0 of +7"));
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal}");
        let places = ShapeRefusal::SignedPlaces { moved };
        assert_eq!(places.checked_error(), Some(places.error_code()), "{places}");
    }
    let extremes = ShapeRefusal::Signed { moved: -2.0, count: i64::MIN, seen: u64::MAX };
    assert_eq!(extremes.to_string(), format!("absorbed -2, {} of +{}", i64::MIN, u64::MAX));
    assert_eq!(extremes.checked_error(), Some(extremes.error_code()));
    // A sign on a text, or before a spec it does not take, is not written.
    assert_eq!(render_template("{t:+}", &["t"], &[ParamValue::text("5")]), None);
    assert_eq!(render_template("{n:+x}", &["n"], &[Int(5)]), None);
}

/// `#.N` writes a `TrimmedFloat` to at most N places without its trailing zeros (then a bare point), at the edges;
/// a plain `f64` there is Rust's own `#`, which keeps them, so it does not render back.
#[test]
fn a_trimmed_hole_drops_the_trailing_zeros_at_the_edges() {
    let cases = [
        (0.0, "0"),
        (1.5, "1.5"),
        (1e-11, "0"),
        (123.4560000000, "123.456"),
        (100.0, "100"),
        (-0.0, "-0"),
        (0.1 + 0.2, "0.3"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "inf"),
        (f64::NEG_INFINITY, "-inf"),
    ];
    for (size, want) in cases {
        let refusal = ShapeRefusal::Trimmed { size: crate::TrimmedFloat(size) };
        assert_eq!(refusal.to_string(), format!("holds {want}"));
        assert_eq!(refusal.checked_error(), Some(refusal.error_code()), "{refusal}");
    }
    // At 0 places a figure has no point, so no zero of it is trailing.
    assert_eq!(render_template("{n:#.0}", &["n"], &[Float(100.0)]).as_deref(), Some("100"));
    assert_eq!(format!("{:#.0}", crate::TrimmedFloat(100.0)), "100");
    let plain = ShapeRefusal::PlainUnderTrim { size: 1.5 };
    assert_eq!(plain.to_string(), "holds 1.5000000000");
    assert_eq!(plain.checked_error(), None);
}

/// `KeptError`'s read-only view: its `id()` and `params()` are the code's, each param in its kind with a text and a
/// carried error by value, and its `Hash` agrees with its `Eq` (a float by its bits: `0.0` and `-0.0` are two keys, a
/// NaN equals itself). Here, not in `tests/kept_error.rs`, whose one test floods the text table.
#[test]
fn a_kept_error_names_its_id_and_params_and_hashes_as_it_compares() {
    use crate::{KeptError, KeptParam};
    use std::collections::HashSet;
    let inner = ErrorCode::of(ErrorId(1), [ParamValue::text("inner")]);
    let code = |figure: f64| {
        ErrorCode::of(
            ErrorId(9),
            [Int(-5), Uint(7), Float(figure), ParamValue::Venue(1), ParamValue::error(inner)],
        )
    };
    let kept = KeptError::from(code(1.5));
    assert_eq!(kept.id(), ErrorId(9));
    let inner_kept = KeptError::from(inner);
    assert_eq!(
        kept.params(),
        [
            KeptParam::Int(-5),
            KeptParam::Uint(7),
            KeptParam::Float(1.5),
            KeptParam::Venue(1),
            KeptParam::Error(Box::new(inner_kept.clone())),
        ]
    );
    assert_eq!(inner_kept.params(), [KeptParam::Text("inner".into())]);
    let keys: HashSet<KeptError> = [1.5, 1.5, 0.0, -0.0, f64::NAN, f64::NAN]
        .map(|x| KeptError::from(code(x)))
        .into_iter()
        .collect();
    assert_eq!(keys.len(), 4, "1.5 once, 0.0 and -0.0 apart, NaN once: {keys:?}");
    assert!(keys.contains(&kept));
}

/// A test vocabulary: an enum of three words, the codes 0..=2.
static SIDES: crate::Vocabulary = crate::Vocabulary::new(901, |code| {
    ["buy", "sell", "flat"].get(usize::from(code)).map(|word| (*word).to_owned())
});
/// The venue vocabulary as a test teaches it (`vike_model` teaches the real one).
static VENUES: crate::Vocabulary =
    crate::Vocabulary::new(crate::VENUE_VOCABULARY, |code| (code == 1).then(|| "binance".into()));

crate::error_enum! {
    /// Every typed kind in a hole: an identity under `{x}` and `{x:?}`, a venue and an enum value under `{x}`.
    #[derive(Debug)]
    enum TypedRefusal with ids TypedRefusalId {
        Named { symbol: String, account: String, mount: String, order: String }
            => "typed.named": "{symbol} on {account:?} for {mount}: {order:?}",
        Coded { venue: String, side: String } => "typed.coded": "{side} on {venue}",
    }
}

/// **A typed kind renders as the words its value's `Display` wrote**: an identity its name (quoted under `?`, as its
/// `Debug` is), a venue and an enum value the word their taught vocabulary holds for the code; a code of a vocabulary
/// this process was never taught, a code it does not hold, and a venue or an enum value under `?` write nothing, so
/// the caller shows the text it holds.
#[test]
fn a_typed_kind_renders_as_its_display_and_an_untaught_code_as_nothing() {
    use crate::{EnumCode, render_template};
    SIDES.teach();
    VENUES.teach();
    let named = TypedRefusal::Named {
        symbol: "BTCUSDT".into(),
        account: "bybit#DEMO".into(),
        mount: "m1".into(),
        order: "c-1".into(),
    };
    let params = [
        ParamValue::symbol("BTCUSDT"),
        ParamValue::account("bybit#DEMO"),
        ParamValue::mount("m1"),
        ParamValue::order("c-1"),
    ];
    let names = ["symbol", "account", "mount", "order"];
    assert_eq!(
        render_template(named.template(), &names, &params).as_deref(),
        Some(named.to_string().as_str())
    );
    let coded = TypedRefusal::Coded { venue: "binance".into(), side: "sell".into() };
    let params = [ParamValue::Venue(1), ParamValue::Enum(EnumCode(901, 1))];
    assert_eq!(
        render_template(coded.template(), &["venue", "side"], &params).as_deref(),
        Some(coded.to_string().as_str())
    );
    assert_eq!(crate::word_of(901, 2).as_deref(), Some("flat"));
    // never taught, a code it does not hold, a venue under `?`, an enum value under `?` or `.2`
    assert_eq!(render_template("{e}", &["e"], &[ParamValue::Enum(EnumCode(999, 0))]), None);
    assert_eq!(render_template("{e}", &["e"], &[ParamValue::Enum(EnumCode(901, 7))]), None);
    assert_eq!(render_template("{v}", &["v"], &[ParamValue::Venue(2)]), None);
    assert_eq!(render_template("{v:?}", &["v"], &[ParamValue::Venue(1)]), None);
    assert_eq!(render_template("{e:?}", &["e"], &[ParamValue::Enum(EnumCode(901, 0))]), None);
    assert_eq!(render_template("{e:.2}", &["e"], &[ParamValue::Enum(EnumCode(901, 0))]), None);
    assert_eq!(render_template("{s:.2}", &["s"], &[ParamValue::symbol("BTCUSDT")]), None);
    // `named` reads the name of every named kind, and nothing else
    assert_eq!(ParamValue::mount("m1").named().as_deref(), Some("m1"));
    assert_eq!(ParamValue::text("t").named().as_deref(), Some("t"));
    assert_eq!(ParamValue::Venue(1).named().as_deref(), Some("binance"));
    assert_eq!(ParamValue::Enum(EnumCode(901, 0)).named().as_deref(), Some("buy"));
    assert_eq!(ParamValue::Enum(EnumCode(999, 0)).named(), None, "never taught");
    assert_eq!(ParamValue::Uint(1).named(), None);
    // a kind is part of a value: a name of one kind is not the same name of another
    assert_ne!(ParamValue::symbol("x"), ParamValue::text("x"));
    assert_ne!(ParamValue::mount("x"), ParamValue::order("x"));
}

/// **A build before the typed kinds drops an error that holds one, and reads the frame** (`before_lists`' reader
/// knows neither the list nor these kinds): a symbol, an account, a mount, an order, an enum value and a venue by its
/// code are each no error to it, and the text and the field after it read, in JSON and msgpack.
#[test]
fn an_old_reader_drops_a_typed_error_and_reads_the_frame() {
    #[derive(serde::Serialize)]
    struct Frame {
        #[serde(with = "crate::code_serde")]
        error: ErrorCode,
        reason: &'static str,
        after: u64,
    }
    for typed in [
        ParamValue::symbol("BTCUSDT"),
        ParamValue::account("binance"),
        ParamValue::mount("m"),
        ParamValue::order("c"),
        ParamValue::Enum(crate::EnumCode(1, 1)),
        ParamValue::Venue(1),
    ] {
        let frame = Frame { error: ErrorCode::of(ErrorId(5), [typed]), reason: "r", after: 9 };
        let json = serde_json::from_str::<before_lists::Frame>(
            &serde_json::to_string(&frame).expect("writes"),
        )
        .expect("the old build reads the frame");
        assert_eq!((json.error, json.reason.as_str(), json.after), (None, "r", 9), "{typed:?}");
        let msgpack = rmp_serde::from_slice::<before_lists::Frame>(
            &rmp_serde::to_vec_named(&frame).expect("writes"),
        )
        .expect("the old build reads the frame");
        assert_eq!((msgpack.error, msgpack.after), (None, 9), "{typed:?}");
    }
}
