//! The generated rows against the kit (each id's number is the FNV of its word, sorted, so a binary search finds every
//! one), and [`super::shown_of`]: the table's words for an error it knows and can render, under the innermost id a
//! carrier carries, its raw form otherwise.

use vike_errors::{ErrorCode, ErrorId, HubKey, ParamValue};

use super::{ENTRIES, entry, entry_of_word};

/// The words of `code` this build's own table gives.
fn words(code: &ErrorCode) -> String {
    super::words_of(HubKey::LOCAL, code)
}

/// `code` as a person reads it under this build's own table.
fn shown(code: &ErrorCode) -> String {
    super::shown_of(HubKey::LOCAL, code)
}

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
    // The error's own id goes in the brackets (B2), and its words need no text beside it.
    let plain = holeless();
    assert_eq!(shown(&bare(plain)), format!("error [{}]: {}", plain.word, plain.template));
    // A value fills its hole; a carried error's own words fill the hole it rides in.
    let outer = one_hole();
    let with = |param| ErrorCode::of(outer.id, [param]);
    assert_eq!(words(&with(ParamValue::text("X"))), outer.template.replace(&hole(outer), "X"));
    assert_eq!(
        words(&with(ParamValue::error(bare(plain)))),
        outer.template.replace(&hole(outer), plain.template)
    );
    // A list fills its hole item by item, `, ` between them and `, …` past its bound, a sub-note in its own words.
    let list = |items: &[ParamValue], more| ParamValue::list(items, more).expect("a list");
    let items = [ParamValue::text("a"), ParamValue::Uint(7), ParamValue::error(bare(plain))];
    let filled = format!("a, 7, {}, {}", plain.template, vike_errors::LIST_MORE);
    assert_eq!(words(&with(list(&items, true))), outer.template.replace(&hole(outer), &filled));
    assert_eq!(words(&with(list(&[], false))), outer.template.replace(&hole(outer), ""));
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
        assert_eq!(shown(&code), format!("error [{}]: {}", plain.word, plain.template));
    }
    let text = ErrorCode::of(carrier.id, [ParamValue::text("X")]);
    assert_eq!(shown(&text), format!("error [{}]: X", carrier.word));
    let unmarked = one_hole();
    let detail = ErrorCode::of(unmarked.id, [ParamValue::error(inner)]);
    assert_eq!(
        shown(&detail),
        format!(
            "error [{}]: {}",
            unmarked.word,
            unmarked.template.replace(&hole(unmarked), plain.template)
        )
    );
}

/// An id this table does not know, a code missing its param and a carried id it does not know: the raw form, never
/// "" (a carried unknown is raw inside its carrier's words).
#[test]
fn an_error_it_cannot_render_shows_its_raw_form() {
    let unknown = ErrorCode::of(ErrorId(0), []);
    assert_eq!(shown(&unknown), "error [#0000000000000000]");
    let outer = one_hole();
    let empty = ErrorCode::of(outer.id, []);
    assert_eq!(shown(&empty), format!("error [{}]", outer.word));
    let carried_unknown = ErrorCode::of(outer.id, [ParamValue::error(unknown)]);
    assert_eq!(
        words(&carried_unknown),
        outer.template.replace(&hole(outer), "error [#0000000000000000]")
    );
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
        assert_eq!(words(&old), rendered, "{id}");
        assert_eq!(shown(&old), format!("error [{id}]: {rendered}"), "{id}");
    }
}

/// **A venue's and an enum value's code are worded here although nothing in this process made one** (each render
/// teaches `vike_model`'s vocabularies first): a code a vocabulary holds fills its hole with its word, an identity its
/// name, a code no vocabulary of this build holds renders the code raw.
#[test]
fn a_code_is_worded_by_the_vocabulary_this_table_teaches() {
    let outer = one_hole();
    let with = |param| ErrorCode::of(outer.id, [param]);
    let filled = |word: &str| outer.template.replace(&hole(outer), word);
    let binance = vike_model::Venue::Binance.code();
    assert_eq!(words(&with(ParamValue::Venue(binance))), filled("binance"));
    assert_eq!(words(&with(ParamValue::Enum(vike_errors::EnumCode(1, 1)))), filled("limit"));
    assert_eq!(words(&with(ParamValue::symbol("BTCUSDT"))), filled("BTCUSDT"));
    assert_eq!(words(&with(ParamValue::account("bybit#DEMO"))), filled("bybit#DEMO"));
    assert_eq!(words(&with(ParamValue::mount("m-1"))), filled("m-1"));
    assert_eq!(words(&with(ParamValue::order("c-1"))), filled("c-1"));
    let raw = format!("error [{}] {}=", outer.word, outer.params[0]);
    let no_venue = words(&with(ParamValue::Venue(200)));
    assert!(no_venue.starts_with(&raw), "no venue holds code 200: {no_venue}");
    let no_enum = words(&with(ParamValue::Enum(vike_errors::EnumCode(1, 999))));
    assert!(no_enum.starts_with(&raw), "{no_enum}");
}

/// **The keyed renders never return "" and never fill a template with params it does not fit**: a code its row
/// fits renders the same under every key (and `shown_of` brackets its id), a code whose param count no longer
/// fits its row and a code no table holds render RAW, and a `KeptError` renders as its code.
#[test]
fn a_keyed_render_fills_a_fitting_row_and_renders_the_rest_raw() {
    use vike_errors::{KeptError, Producer};
    let row = one_hole();
    let code = ErrorCode::of(row.id, [ParamValue::Int(7)]);
    let key = HubKey::of_address_hash(Producer::Tradehub, 1);
    assert_eq!(super::words_of(key, &code), words(&code));
    assert_eq!(super::words_of(HubKey::LOCAL, &KeptError::from(code)), words(&code));
    let shown_words = vike_utility::errors::render_refusal(row.word, words(&code));
    assert_eq!(super::shown_of(key, &code), shown_words);
    assert!(std::ptr::eq(super::entry_of(key, row.id).expect("found"), row));

    let unfit = ErrorCode::of(row.id, []);
    assert_eq!(super::words_of(key, &unfit), format!("error [{}]", row.word));
    let extra = ErrorCode::of(row.id, [ParamValue::Int(7), ParamValue::Uint(8)]);
    assert_eq!(
        super::words_of(key, &extra),
        format!("error [{}] {}=7, p1=8", row.word, row.params[0])
    );
    let unknown = ErrorCode::of(ErrorId(0xabc), [ParamValue::text("x")]);
    assert_eq!(super::words_of(key, &unknown), "error [#0000000000000abc] p0=x");
    assert_eq!(super::shown_of(key, &unknown), "error [#0000000000000abc] p0=x");
}

/// **The served catalog is one blob and its digest**: the digest is the FNV-1a 64 of the blob, the same on every
/// read, taught to the kit by `teach_catalog`; the blob holds every row, every vocabulary and no section yet; the same
/// build's blob sits under a quarter of each of the catalog verb's caps, and the worst case (three relayed sections,
/// each a whole table that differs) under both caps.
#[test]
fn the_served_catalog_is_its_blob_and_its_digest_under_the_caps() {
    use vike_hub_protocol::catalog_blob::pack;
    use vike_hub_protocol::limits::{CATALOG_PACKED_MAX_LEN, CATALOG_UNPACKED_MAX_LEN};
    let (digest, blob) = super::served::served();
    assert_eq!(digest, vike_utility::fnv::fnv1a64(blob));
    assert_eq!(super::served::served().0, digest, "built once");
    super::teach_catalog();
    assert_eq!(vike_errors::served_catalog().map(|(digest, _)| digest), Some(digest));

    let read: serde_json::Value = serde_json::from_slice(blob).expect("a JSON blob");
    assert_eq!(read["entries"].as_array().map(Vec::len), Some(ENTRIES.len()));
    assert_eq!(read["vocabularies"].as_array().map(Vec::len), Some(vike_model::VOCABULARIES.len()));
    assert_eq!(read["sections"].as_array().map(Vec::len), Some(0));
    let first = &read["entries"][0];
    assert_eq!(first[0].as_u64(), Some(ENTRIES[0].id.0));
    assert_eq!(first[1].as_str(), Some(ENTRIES[0].word));

    assert!(blob.len() < CATALOG_UNPACKED_MAX_LEN / 4, "same build: {} bytes", blob.len());
    assert!(pack(blob).len() < CATALOG_PACKED_MAX_LEN / 4, "same build packed");
    use vike_errors::Producer;
    let worst = super::served::blob_of(&[
        (Producer::Gatewayhub, ENTRIES),
        (Producer::Datahub, ENTRIES),
        (Producer::Tradehub, ENTRIES),
    ]);
    assert!(worst.len() <= CATALOG_UNPACKED_MAX_LEN, "worst case: {} bytes", worst.len());
    assert!(pack(&worst).len() <= CATALOG_PACKED_MAX_LEN, "worst case packed");
    assert_eq!(vike_hub_protocol::catalog_blob::unpack(&pack(&worst)).as_deref(), Some(&worst[..]));
}

/// **The display helper writes a code held through `code_serde` as its words**, a wire writer as its number, and
/// `Rendered` is one code's words.
#[test]
fn the_display_helper_writes_words_and_a_wire_writes_numbers() {
    #[derive(serde::Serialize)]
    struct Reply {
        #[serde(with = "vike_errors::code_serde")]
        error: ErrorCode,
        #[serde(with = "vike_errors::code_serde::option")]
        none: Option<ErrorCode>,
    }
    super::teach_catalog();
    vike_errors::display_edge();
    let row = holeless();
    let reply = Reply { error: ErrorCode::of(row.id, []), none: None };
    let shown = super::display::json(HubKey::LOCAL, &reply).expect("writes");
    assert_eq!(shown, serde_json::json!({ "error": row.template, "none": null }));
    let wire = vike_errors::display::within_wire(|| serde_json::to_value(&reply)).expect("writes");
    assert_eq!(wire["error"]["id"].as_u64(), Some(row.id.0));
    assert_eq!(super::display::Rendered::of(HubKey::LOCAL, &reply.error).as_str(), row.template);
}

/// **A retired id is read from the generated list** (empty until a catalog marks one).
#[test]
fn no_id_of_the_table_is_retired_yet() {
    assert!(ENTRIES.iter().all(|row| !super::retired(row.id)));
}

/// A framed id with a param and neither a float nor a foreign position: the plain case of the run-time check.
fn typed_row() -> &'static super::Entry {
    let plain = |row: &&super::Entry| {
        !row.params.is_empty()
            && super::framing(row.id) == super::Framing::Framed
            && super::foreign_positions(row.id) == 0
            && super::float_positions(row.id) == 0
    };
    ENTRIES.iter().find(plain).expect("some framed catalog declares a param")
}

/// `row`'s code with `first` as its first param and a number at every other.
fn code_with(row: &super::Entry, at: usize, param: ParamValue) -> ErrorCode {
    let mut params = vec![ParamValue::Uint(1); row.params.len()];
    params[at] = param;
    ErrorCode::new(row.id, &params).expect("a row's own param count fits a code")
}

/// **The run-time check**: a `Text` param, and a list's `Text` item, fail at a position the variant does not declare
/// `Foreign`; a typed param passes; and the words name the id and the param.
#[test]
fn a_text_param_fails_where_the_variant_declares_no_foreign() {
    let row = typed_row();
    let judged =
        |param: ParamValue| super::test_support::text_only_foreign(&code_with(row, 0, param));
    assert_eq!(judged(ParamValue::Uint(7)), Ok(()));
    let refused = judged(ParamValue::text("our words")).expect_err("a Text at a typed position");
    assert!(refused.contains(row.word) && refused.contains(row.params[0]), "{refused}");
    assert!(judged(ParamValue::text("NaN")).is_err(), "no float position: `NaN` is text here");
    let list = |item: ParamValue| {
        ParamValue::list(&[ParamValue::Uint(1), item], false).expect("two items")
    };
    assert_eq!(judged(list(ParamValue::Uint(2))), Ok(()));
    assert!(judged(list(ParamValue::text("ours"))).is_err());
    assert_eq!(
        judged(list(ParamValue::text("-inf"))),
        Ok(()),
        "a float list's item that is not finite"
    );
}

/// **The float rule**: at a float position a `Text` passes only as the renderer's spelling of a float that is not
/// finite.
#[test]
fn a_text_at_a_float_position_passes_only_as_a_float_that_is_not_finite() {
    let &(id, bits) = super::FLOAT_POSITIONS.first().expect("some catalog declares a float");
    let row = entry(id).expect("a float row is a row");
    let at = bits.trailing_zeros() as usize;
    for (text, passes) in
        [("NaN", true), ("inf", true), ("-inf", true), ("nan", false), ("1.5", false)]
    {
        let judged =
            super::test_support::text_only_foreign(&code_with(row, at, ParamValue::text(text)));
        assert_eq!(judged.is_ok(), passes, "{text}: {judged:?}");
    }
    assert_eq!(
        super::test_support::text_only_foreign(&code_with(row, at, ParamValue::float(1.5))),
        Ok(())
    );
}

/// **The nested walk**: a framed nested code is held to the rule at any depth, a bridge's is not walked, and a code
/// of any other unframed catalog fails by being there.
#[test]
fn a_nested_code_is_judged_by_its_catalogs_framing() {
    let row = typed_row();
    let nest = |inner: ErrorCode| code_with(row, 0, ParamValue::error(inner));
    let worded = code_with(row, 0, ParamValue::text("our words"));
    assert_eq!(
        super::test_support::nested_foreign(&worded),
        Ok(()),
        "a code's own params are not the nested walk's"
    );
    assert!(super::test_support::nested_foreign(&nest(worded)).is_err());
    assert!(super::test_support::nested_foreign(&nest(nest(worded))).is_err(), "depth first");
    assert_eq!(
        super::test_support::nested_foreign(&nest(nest(code_with(row, 0, ParamValue::Uint(1))))),
        Ok(())
    );
    let of = |bridge: bool| {
        let &(id, _) = super::UNFRAMED_IDS
            .iter()
            .find(|unframed| {
                unframed.1 == bridge && entry(unframed.0).is_some_and(|e| !e.params.is_empty())
            })
            .expect("the table holds a bridge's id and another unframed one, each with a param");
        code_with(entry(id).expect("found above"), 0, ParamValue::text("its words"))
    };
    assert_eq!(
        super::test_support::nested_foreign(&nest(of(true))),
        Ok(()),
        "a bridge's code is not walked"
    );
    let refused = super::test_support::nested_foreign(&nest(of(false)))
        .expect_err("an unframed catalog's code");
    assert!(refused.contains("UNFRAMED"), "{refused}");
    assert_eq!(
        super::framing(ErrorId(1)),
        super::Framing::Framed,
        "an id no row holds reads as framed"
    );
}
