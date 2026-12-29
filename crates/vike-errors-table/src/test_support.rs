//! **The run-time check of a frame's params** (the refusal frame's spec, R6), `test-support` only: a TEST's assertion
//! over a code it built, never a writer's, so no shipped build compiles it.
//!
//! [`assert_text_only_foreign`] fails a code that carries a `Text` where its variant declares no
//! `vike_errors::Foreign`, and [`assert_nested_foreign`] walks the codes nested in it. Both read the generated
//! columns through [`crate::framing`], [`crate::foreign_positions`] and [`crate::float_positions`].

use vike_errors::{CodeView, ErrorCode, ParamValue};

use crate::{Framing, entry, float_positions, foreign_positions, framing};

/// The run-time check of a framed catalog's sample (the module doc): panic unless every `Text` param of `error`
/// sits at a `Foreign` position of its variant and every `Text` item of a list at a `ListForeign` one, then
/// [`assert_nested_foreign`]. One `Text` passes elsewhere: `NaN`, `inf` or `-inf` at a float position (and as a
/// list's item: the table does not say what a list holds), the one way a float that is not finite travels.
///
/// # Panics
/// On the first param that breaks the rule, naming the id and the param.
pub fn assert_text_only_foreign(error: &impl CodeView) {
    if let Err(why) = text_only_foreign(&error.code()) {
        panic!("{why}");
    }
}

/// The nested walk of [`assert_text_only_foreign`]: every `Error` param of `code`, depth first, is held to the same
/// rule when its catalog is framed ([`framing`]), is NOT walked when it is a bridge's, and fails when its catalog is
/// unframed for any other reason (a CLI's or a display edge's code has no business inside a frame). `code`'s own
/// params are not judged.
///
/// # Panics
/// On the first nested code that breaks the rule.
pub fn assert_nested_foreign(code: &ErrorCode) {
    if let Err(why) = nested_foreign(code) {
        panic!("{why}");
    }
}

/// [`assert_text_only_foreign`]'s rule over `code`, `Err` with the words of the panic.
pub(crate) fn text_only_foreign(code: &ErrorCode) -> Result<(), String> {
    let non_finite = |param: &ParamValue| match param {
        ParamValue::Text(text) => {
            matches!(text.get().as_deref(), Some("NaN" | "inf" | "-inf"))
        }
        _ => false,
    };
    let row = entry(code.id);
    let word = row.map_or_else(|| format!("#{:016x}", code.id.0), |row| row.word.to_string());
    let foreign = foreign_positions(code.id);
    let floats = float_positions(code.id);
    for (at, param) in code.params().iter().enumerate() {
        let name = row.and_then(|row| row.params.get(at)).copied().unwrap_or("?");
        let marked = |bits: u8| (bits >> at) & 1 == 1;
        if marked(foreign) {
            continue;
        }
        match param {
            ParamValue::Text(_) if !(marked(floats) && non_finite(param)) => {
                return Err(format!(
                    "{word}: its param `{name}` travels as Text and its field is no `vike_errors::Foreign`: type the \
                     field (a number, a vocabulary value, a nested code), or make it a `Foreign` when a venue, the OS \
                     or a person wrote the words"
                ));
            }
            ParamValue::List(_) => {
                let (items, _) = param.list_items().unwrap_or_default();
                if items.iter().any(|item| matches!(item, ParamValue::Text(_)) && !non_finite(item))
                {
                    return Err(format!(
                        "{word}: its list `{name}` holds Text items and its field is no `vike_errors::ListForeign`: \
                         build the list from typed items, or make it a `ListForeign`"
                    ));
                }
            }
            _ => {}
        }
    }
    nested_foreign(code)
}

/// [`assert_nested_foreign`]'s walk over `code`'s `Error` params.
pub(crate) fn nested_foreign(code: &ErrorCode) -> Result<(), String> {
    for param in code.params() {
        let ParamValue::Error(inner) = param else { continue };
        // A nested code the table dropped travels as no params at all: nothing to judge.
        let Some(inner) = inner.get() else { continue };
        match framing(inner.id) {
            Framing::Bridge => {}
            Framing::Framed => text_only_foreign(&inner)?,
            Framing::Unframed => {
                let word = entry(inner.id).map_or("?", |row| row.word);
                return Err(format!(
                    "a frame nests the code {word} (#{:016x}), whose catalog is UNFRAMED \
                     (xtask/src/errors_table_unframed.rs): a CLI's, a display edge's or a start-only catalog's code \
                     rides no frame. Build the hub's own code at the boundary, or take the catalog's row off",
                    inner.id.0
                ));
            }
        }
    }
    Ok(())
}
