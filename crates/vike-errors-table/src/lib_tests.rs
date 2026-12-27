//! The generated rows against the kit (each id's number is the FNV of its word, sorted, so a binary search finds every
//! one), and [`super::shown`]: the table's words for an error it knows and can render, under the innermost id a
//! carrier carries, today's text otherwise.

use vike_errors::{ErrorCode, ErrorId, ParamValue};

use super::{ENTRIES, entry, entry_of_word, shown, words};

/// The generator's FNV (xtask's) and the screens' (`vike_utility::fnv`) agree on every row, and the rows are sorted
/// strictly by number, so every id is found by its number and by its word.
#[test]
fn every_row_is_found_by_its_number_and_its_word() {
    assert!(!ENTRIES.is_empty(), "the generated table holds no id");
    for row in ENTRIES {
        assert_eq!(
            row.id,
            ErrorId(vike_utility::fnv::fnv1a64(row.word.as_bytes())),
            "{}",
            row.word
        );
        assert!(std::ptr::eq(entry(row.id).expect("found by number"), row), "{}", row.word);
        assert!(std::ptr::eq(entry_of_word(row.word).expect("found by word"), row), "{}", row.word);
    }
    assert!(ENTRIES.windows(2).all(|pair| pair[0].id < pair[1].id), "sorted, no number twice");
    assert!(entry_of_word("no.such.id").is_none());
}

/// A row with no param and no hole, and one whose template is one plain hole of its one param.
fn holeless() -> &'static super::Entry {
    ENTRIES
        .iter()
        .find(|row| row.params.is_empty() && !row.template.contains(['{', '}']))
        .expect("a template with no hole")
}
fn one_hole() -> &'static super::Entry {
    ENTRIES
        .iter()
        .find(|row| {
            row.carries.is_none()
                && row.params.len() == 1
                && row.template.matches('{').count() == 1
                && row.template.contains(&hole(row))
        })
        .expect("a template with one plain hole")
}
fn hole(row: &super::Entry) -> String {
    format!("{{{}}}", row.params[0])
}

#[test]
fn an_error_the_table_renders_shows_the_tables_words() {
    let bare = |row: &super::Entry| ErrorCode::of(row.id, []);
    // The error's own id goes in the brackets (B2), never the record's headline beside it, and its words need no
    // text: a record that carries none shows them all the same.
    let plain = holeless();
    for (id, text) in
        [(Some("order.venue_refused"), "the old text"), (None, "the old text"), (None, "")]
    {
        assert_eq!(
            shown(Some(&bare(plain)), id, text),
            format!("error [{}]: {}", plain.word, plain.template)
        );
    }
    // A value fills its hole; a carried error's own words fill the hole it rides in.
    let outer = one_hole();
    let with = |param| ErrorCode::of(outer.id, [param]);
    assert_eq!(
        words(&with(ParamValue::text("X"))),
        Some(outer.template.replace(&hole(outer), "X"))
    );
    assert_eq!(
        words(&with(ParamValue::error(bare(plain)))),
        Some(outer.template.replace(&hole(outer), plain.template))
    );
    // A list fills its hole item by item, `, ` between them and `, …` past its bound, a sub-note in its own words.
    let list = |items: &[ParamValue], more| ParamValue::list(items, more).expect("a list");
    let items = [ParamValue::text("a"), ParamValue::Uint(7), ParamValue::error(bare(plain))];
    let filled = format!("a, 7, {}, {}", plain.template, vike_errors::LIST_MORE);
    assert_eq!(
        words(&with(list(&items, true))),
        Some(outer.template.replace(&hole(outer), &filled))
    );
    assert_eq!(words(&with(list(&[], false))), Some(outer.template.replace(&hole(outer), "")));
}

/// A carrier (`Entry::carries`, `error_enum!`'s `carries`) is bracketed under the error it carries, at any depth: the
/// specific id (B2), as the macro's `shown_id()`, in the carrier's own words. A row that carries an error in a param
/// it does not mark keeps its own id, and so does a carrier whose param holds no error.
#[test]
fn a_carrier_shows_the_innermost_id_it_carries() {
    let plain = holeless();
    let inner = ErrorCode::of(plain.id, []);
    let carrier = ENTRIES
        .iter()
        .find(|row| row.carries == Some(0) && row.params.len() == 1 && row.template == hole(row))
        .expect("a carrier whose words are its carried error's");
    let once = ErrorCode::of(carrier.id, [ParamValue::error(inner)]);
    let twice = ErrorCode::of(carrier.id, [ParamValue::error(once)]);
    for code in [once, twice] {
        assert_eq!(
            shown(Some(&code), Some("order.venue_refused"), "the old text"),
            format!("error [{}]: {}", plain.word, plain.template)
        );
    }
    let text = ErrorCode::of(carrier.id, [ParamValue::text("X")]);
    assert_eq!(shown(Some(&text), None, ""), format!("error [{}]: X", carrier.word));
    let unmarked = one_hole();
    let detail = ErrorCode::of(unmarked.id, [ParamValue::error(inner)]);
    assert_eq!(
        shown(Some(&detail), None, ""),
        format!(
            "error [{}]: {}",
            unmarked.word,
            unmarked.template.replace(&hole(unmarked), plain.template)
        )
    );
}

#[test]
fn an_error_it_cannot_render_shows_todays_text() {
    // No error, an id this table does not know, a hole with no value, a carried id it does not know: the record's id
    // word and text, `render_refusal_or_text`, as before.
    assert_eq!(shown(None, Some("an.id"), "the text"), "error [an.id]: the text");
    assert_eq!(shown(None, None, "the text"), "the text");
    let unknown = ErrorCode::of(ErrorId(0), []);
    assert_eq!(shown(Some(&unknown), Some("an.id"), "the text"), "error [an.id]: the text");
    let outer = one_hole();
    let empty = ErrorCode::of(outer.id, []);
    assert_eq!(shown(Some(&empty), None, "the text"), "the text");
    let carried_unknown = ErrorCode::of(outer.id, [ParamValue::error(unknown)]);
    assert_eq!(words(&carried_unknown), None);
}

/// **An old paper refusal in words still renders** (the strings audit's P10, 2026-12-13): the paper book's five
/// free-text refusals took typed successors under NEW ids, and an error an older build journaled or sent (a retired
/// id and ONE text param, its check's words) renders those words as it did, under the retired id
/// (`crates/vike-paper/src/refusals.rs`'s module doc; `refusals_tests.rs` pins the bytes the producer wrote).
#[test]
fn an_old_paper_refusal_in_words_still_renders() {
    let words_of = "paper-quote-currency: USDJPY is quoted in JPY, and a paper book is one USD ledger: a {brace}";
    for (id, rendered) in [
        ("paper.order.unpriced", words_of.to_string()),
        ("paper.order.terms_unheld", words_of.to_string()),
        ("paper.order.no_quote_side", words_of.to_string()),
        ("paper.order.post_only_cross", format!("{words_of}: refused, nothing rests")),
        ("paper.cancel.post_only_cross_at_release", format!("{words_of}: canceled at its release")),
    ] {
        let row =
            entry_of_word(id).unwrap_or_else(|| panic!("{id}: a retired id stays in the table"));
        let old = ErrorCode::of(row.id, [ParamValue::text(words_of)]);
        assert_eq!(words(&old).as_deref(), Some(rendered.as_str()), "{id}");
        assert_eq!(shown(Some(&old), None, ""), format!("error [{id}]: {rendered}"), "{id}");
    }
}

/// **A venue's and an enum value's code are worded here although nothing in this process made one** ([`words`] teaches
/// `vike_model`'s vocabularies first): a code a vocabulary holds fills its hole with its word, an identity its name, a
/// code no vocabulary of this build holds writes nothing, so the screen shows the record's text.
#[test]
fn a_code_is_worded_by_the_vocabulary_this_table_teaches() {
    let outer = one_hole();
    let with = |param| ErrorCode::of(outer.id, [param]);
    let filled = |word: &str| Some(outer.template.replace(&hole(outer), word));
    let binance = vike_model::Venue::Binance.code();
    assert_eq!(words(&with(ParamValue::Venue(binance))), filled("binance"));
    assert_eq!(words(&with(ParamValue::Enum(vike_errors::EnumCode(1, 1)))), filled("limit"));
    assert_eq!(words(&with(ParamValue::symbol("BTCUSDT"))), filled("BTCUSDT"));
    assert_eq!(words(&with(ParamValue::account("bybit#DEMO"))), filled("bybit#DEMO"));
    assert_eq!(words(&with(ParamValue::mount("m-1"))), filled("m-1"));
    assert_eq!(words(&with(ParamValue::order("c-1"))), filled("c-1"));
    assert_eq!(words(&with(ParamValue::Venue(200))), None, "no venue holds code 200");
    assert_eq!(words(&with(ParamValue::Enum(vike_errors::EnumCode(1, 999)))), None);
    assert_eq!(shown(Some(&with(ParamValue::Venue(200))), None, "the text"), "the text");
}
