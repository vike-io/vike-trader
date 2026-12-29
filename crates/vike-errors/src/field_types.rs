//! Two field types a template writes in a shape no plain type has:
//! - [`List`]: a list of items as ONE param of the list kind ([`ParamValue::List`]): numbers, texts or sub-notes (a
//!   refusal enum, rendered by its own template), at most [`MAX_LIST_ITEMS`], then a [`LIST_MORE`] mark. A hole writes
//!   its items with `, ` between them, each under the hole's own spec (`{sizes:#.8}`). A composite item (a symbol and
//!   its size), an affix (`#{row}`) or backticks are a sub-note item: no template syntax of their own.
//! - [`TrimmedFloat`]: a figure that a `{x:#.N}` hole writes to at most N places, with its trailing zeros (then a bare
//!   point) dropped (`0.1`, not `0.1000000000`). It travels as a `Float`.
//!
//! Each type's `Display` (and a [`List`]'s `Debug` and `LowerHex`) and [`crate::render_template`] write through the
//! SAME function (`crate::write_items`, [`write_trimmed`]), so an `error_enum!` variant with such a field renders back
//! to its text, which is the gate.

use core::fmt::{self, Write as _};

use crate::interned::EVICTED_TEXT;
use crate::{AsParam, ErrorCode, ErrorId, ParamValue};

/// The most items a [`List`] lists. Past them it keeps a `more` mark, written [`LIST_MORE`] once in place of the rest.
pub const MAX_LIST_ITEMS: usize = 32;

/// What a [`List`] writes in place of its items past [`MAX_LIST_ITEMS`]: a mark, not words. A line that says HOW
/// many it left out says so in its own words: its producer lists a slice and carries the count as a field beside it.
pub const LIST_MORE: &str = "…";

/// What [`List::of`] lists: a value with a kind ([`AsParam`]) and the words a person reads for it. The integers, the
/// floats, [`TrimmedFloat`], text, and every `error_enum!` refusal (a sub-note item; its expansion implements it). Not
/// a [`List`]: a list is one level only, so a list of lists does not compile.
pub trait ListItem: AsParam + fmt::Display {
    /// Whether this item's param renders back to its `Display`: a refusal's `checked_error()` (`error_enum!`'s
    /// expansion), always for a scalar.
    fn renders_back(&self) -> bool {
        true
    }
}

macro_rules! list_item {
    ($($t:ty),*) => {$(impl ListItem for $t {})*};
}
list_item!(i64, i32, i16, i8, isize, u64, u32, u16, u8, usize, f64, f32, str, String, TrimmedFloat);

impl<T: ListItem + ?Sized> ListItem for &T {
    fn renders_back(&self) -> bool {
        (**self).renders_back()
    }
}

/// A list of items as ONE param of the list kind (the module doc). Build it with [`List::of`] (items by their kind)
/// or [`List::texts`] (each item as the text of its `Display`).
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct List {
    items: Box<[ParamValue]>,
    more: bool,
    /// Each sub-note item's code, its words (its `Display`) and whether that code renders back to them: what this
    /// type's `Display` writes for it (a field has no table) and what the gate is handed ([`List::notes_words`]).
    notes: Box<[(ErrorCode, String, bool)]>,
}

impl List {
    /// `items` by their kind: a number as a number (a float that is not finite as its text, as
    /// [`ParamValue::float`]), a text as a text, a refusal as a sub-note with its own words. At most
    /// [`MAX_LIST_ITEMS`], then the `more` mark for the rest.
    #[must_use]
    pub fn of<T: ListItem>(items: impl IntoIterator<Item = T>) -> Self {
        let (mut params, mut notes, mut more) = (Vec::new(), Vec::new(), false);
        for (at, item) in items.into_iter().enumerate() {
            if at == MAX_LIST_ITEMS {
                more = true;
                break;
            }
            let param = match item.as_param() {
                // One level only: no `ListItem` is a list, and an item whose kind is one anyway is its words.
                ParamValue::List(_) => ParamValue::text(&item.to_string()),
                ParamValue::Error(code) => {
                    notes.push((code.written(), item.to_string(), item.renders_back()));
                    ParamValue::Error(code)
                }
                param => param,
            };
            params.push(param);
        }
        List { items: params.into(), more, notes: notes.into() }
    }

    /// `items`, each written as its `Display` (the text of an id, a symbol, an account, a mount id): at most
    /// [`MAX_LIST_ITEMS`], then the `more` mark for the rest. [`List::of`] of their texts, but a call site
    /// instantiates only this loop: the list is built out of line ([`List::of_texts`]), so a catalog's notes add no
    /// `List::of` body a site to the crate that says them, nor to one that instantiates its generic code (F0
    /// 2026-12-13: with a body a site, `Engine::accepts_extra_symbol` stopped inlining its set's probe, folio-core
    /// +3 instructions a bar).
    #[must_use]
    pub fn texts<T: fmt::Display>(items: impl IntoIterator<Item = T>) -> Self {
        let mut texts = Vec::new();
        for item in items {
            if texts.len() == MAX_LIST_ITEMS {
                return List::of_texts(texts, true);
            }
            texts.push(item.to_string());
        }
        List::of_texts(texts, false)
    }

    /// [`List::texts`]'s list, out of line: each text a `Text` item, as [`List::of`] makes a `String`'s.
    #[inline(never)]
    fn of_texts(texts: Vec<String>, more: bool) -> Self {
        List {
            items: texts.iter().map(|text| ParamValue::text(text)).collect(),
            more,
            notes: Box::default(),
        }
    }

    /// Its sub-notes' words as ONE bundle under its key ([`notes_key`]), each sub-note's words with their length, or
    /// [`NO_WORDS`] for one whose code does not render back to them: what `error_enum!`'s `checked_error()` hands the
    /// renderer for a list field, in the one slot a field has (`crate::param_of`'s ⚠), and what the renderer reads
    /// back beside the list's `Error` items ([`handed_notes`]). `None` while it holds no sub-note.
    pub(crate) fn notes_words(&self) -> Option<(ErrorCode, String)> {
        if self.notes.is_empty() {
            return None;
        }
        let mut bundle = String::new();
        for (_, words, back) in &self.notes {
            if *back {
                // Writing into a `String` cannot fail.
                let _ = write!(bundle, "{}:{words}", words.len());
            } else {
                bundle.push(NO_WORDS);
            }
        }
        Some((notes_key(self.as_param()), bundle))
    }

    /// The items under `spec`, through the renderer's own list writer (`crate::write_items`), each sub-note in its
    /// own words. A spec an item cannot take writes the items with none, which the gate then refuses (the renderer
    /// writes nothing for it).
    ///
    /// shortcut: an item the text table dropped (`crate::interned`'s shortcut) writes [`EVICTED_TEXT`] for the whole
    /// list; a `List` is built for the refusal that holds it, which is put into words at once.
    fn write(&self, f: &mut fmt::Formatter<'_>, spec: &str) -> fmt::Result {
        let words = |code: ErrorCode| {
            self.notes.iter().find(|(known, ..)| *known == code).map(|(_, words, _)| words.clone())
        };
        let mut out = String::new();
        let mut written = crate::write_items(&mut out, &self.items, self.more, spec, &words);
        if written.is_none() {
            out.clear();
            written = crate::write_items(&mut out, &self.items, self.more, "", &words);
        }
        f.write_str(if written.is_some() { &out } else { EVICTED_TEXT })
    }
}

/// What stands in a list's bundle ([`List::notes_words`]) for a sub-note handed no words: no length starts with it.
const NO_WORDS: char = '-';

/// The key a list param's sub-notes' words travel under from its field to the renderer ([`List::notes_words`]): an
/// error of id 0, which no catalog holds, whose one param is the list, so a screen's table answers it with none.
pub(crate) fn notes_key(list: ParamValue) -> ErrorCode {
    ErrorCode::of(ErrorId(0), [list])
}

/// The words `carried` holds under the key of `list` (whose items are `items`) for its sub-notes, each beside its
/// item's code ([`List::notes_words`]'s bundle, in item order); none when it lists no sub-note or no field handed
/// them (a screen's table, a list read off a wire).
pub(crate) fn handed_notes(
    list: ParamValue,
    items: &[ParamValue],
    carried: &dyn Fn(ErrorCode) -> Option<String>,
) -> Vec<(ErrorCode, String)> {
    let mut notes = Vec::new();
    if !items.iter().any(|item| matches!(item, ParamValue::Error(_))) {
        return notes;
    }
    let Some(bundle) = carried(notes_key(list)) else { return notes };
    let mut rest = bundle.as_str();
    for item in items {
        let ParamValue::Error(code) = item else { continue };
        if let Some(after) = rest.strip_prefix(NO_WORDS) {
            rest = after;
            continue;
        }
        let Some((len, after)) = rest.split_once(':') else { break };
        let Some(words) = len.parse::<usize>().ok().and_then(|len| after.get(..len)) else { break };
        rest = &after[words.len()..];
        notes.push((code.written(), words.to_owned()));
    }
    notes
}

/// The words `notes` ([`handed_notes`]) hold for `code`.
pub(crate) fn note_words(notes: &[(ErrorCode, String)], code: ErrorCode) -> Option<String> {
    notes.iter().find(|(known, _)| *known == code).map(|(_, words)| words.clone())
}

/// The spec a `{x:SPEC}` hole names, rebuilt from the formatter that writes it: what the renderer reads in the
/// template (`render_template`'s list), so one writer serves both sides.
fn spec_of(f: &fmt::Formatter<'_>) -> String {
    match (f.sign_plus(), f.alternate(), f.sign_aware_zero_pad(), f.width(), f.precision()) {
        (true, .., Some(places)) => format!("+.{places}"),
        (true, ..) => "+".to_owned(),
        (_, true, .., Some(places)) => format!("#.{places}"),
        (_, _, true, Some(width), _) => format!("0{width}"),
        (.., Some(places)) => format!(".{places}"),
        _ => String::new(),
    }
}

impl fmt::Display for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, &spec_of(f))
    }
}

/// A `{x:?}` hole: each item as the renderer writes it under `?` (a text quoted).
impl fmt::Debug for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, "?")
    }
}

/// A `{x:x}` hole: each integer item in hex.
impl fmt::LowerHex for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, "x")
    }
}

impl AsParam for List {
    fn as_param(&self) -> ParamValue {
        // `List::of` holds at most MAX_LIST_ITEMS items and no list, so the kind takes it
        ParamValue::list(&self.items, self.more).unwrap_or_else(|| ParamValue::text(EVICTED_TEXT))
    }
}

/// A figure that a `{x:#.N}` hole writes to at most N places, with its trailing zeros and then a bare point dropped
/// (the module doc). Under any other spec it writes as its `f64` does. It travels as [`ParamValue::float`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimmedFloat(pub f64);

impl fmt::Display for TrimmedFloat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (f.alternate(), f.precision()) {
            (true, Some(places)) => write_trimmed(f, self.0, places),
            _ => fmt::Display::fmt(&self.0, f),
        }
    }
}

impl AsParam for TrimmedFloat {
    fn as_param(&self) -> ParamValue {
        ParamValue::float(self.0)
    }
}

/// `n` to `places` places, with its trailing zeros and then a bare point dropped: [`TrimmedFloat`]'s `{x:#.N}`, and
/// the renderer's. A figure that Rust writes with no point (`NaN`, `inf`, any figure at 0 places) keeps every digit.
pub(crate) fn write_trimmed(out: &mut impl fmt::Write, n: f64, places: usize) -> fmt::Result {
    let fixed = format!("{n:.places$}");
    let kept = if fixed.contains('.') {
        fixed.trim_end_matches('0').trim_end_matches('.')
    } else {
        &fixed
    };
    out.write_str(kept)
}

/// **Words we did not write** (the refusal frame's spec, §1.1): what the OS, a library, a venue, a child, a setting, a
/// person's request, a path or a strategy said, carried as a `Text` param as it was said. Built ONLY by its typed
/// constructors, each from a source type that cannot hold our own sentence: no constructor takes a `&str`, a
/// `String`, a `&Path` or a `&dyn Error`, and it has no `From` of any text and no `Deserialize`
/// (`crate::foreign::read_wire` reads one inside a codec's `deserialize_with`).
///
/// ```compile_fail
/// let _ = vike_errors::Foreign::library(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::venue(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::child(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::setting(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::request(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::stderr(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::path(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::panic(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::strategy(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::io(&format!("ours"));
/// ```
/// ```compile_fail
/// let _ = vike_errors::Foreign::from(String::new());
/// ```
/// ```compile_fail
/// let _ = vike_errors::ForeignPath::from(std::path::PathBuf::new());
/// ```
/// ```compile_fail
/// let _ = vike_errors::StrategyText::from(String::new());
/// ```
/// ```compile_fail
/// let _: vike_errors::Foreign = serde_json::from_str("\"ours\"").unwrap();
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Foreign(Box<str>);

impl Foreign {
    /// The words as they were said, for the kit's own constructors.
    pub(crate) fn said(words: impl Into<Box<str>>) -> Self {
        Foreign(words.into())
    }

    /// What the OS or a library said through `io`: an OS error, a bare kind (std's own words), or a payload that is a
    /// [`crate::LibraryIo`]. Anything else is OURS (a text payload `io::Error::new(kind, format!(..))` built, or a coded
    /// one): a `debug_assert!` fails it in tests, and in release it is `Err(OursInIo)`, so the caller writes the
    /// `kind()`'s word and logs once (the kit links no tracing).
    ///
    /// # Errors
    /// [`crate::OursInIo`] for an io error our own code built.
    pub fn io(error: &std::io::Error) -> Result<Foreign, crate::OursInIo> {
        let payload = error.get_ref();
        if error.raw_os_error().is_some() || payload.is_none() {
            return Ok(Foreign::said(error.to_string()));
        }
        if let Some(library) =
            payload.and_then(|payload| payload.downcast_ref::<crate::LibraryIo>())
        {
            return Ok(Foreign::said(library.to_string()));
        }
        debug_assert!(payload.is_none(), "Foreign::io of an io error our own code built");
        Err(crate::OursInIo)
    }

    /// What a library said: `E` is a calling crate's newtype over that library's error ([`crate::ForeignLibrary`]).
    #[must_use]
    pub fn library<E: crate::ForeignLibrary>(error: &E) -> Foreign {
        Foreign::said(error.to_string())
    }

    /// What a venue said.
    #[must_use]
    pub fn venue(text: &impl crate::VenueSource) -> Foreign {
        Foreign::said(text.venue_text())
    }

    /// What a child process or a compiler said.
    #[must_use]
    pub fn child(output: &impl crate::ChildSource) -> Foreign {
        Foreign::said(output.child_text())
    }

    /// A settings or profile value, as read.
    #[must_use]
    pub fn setting(value: &impl crate::SettingSource) -> Foreign {
        Foreign::said(value.setting_text())
    }

    /// A word a person sent in a request.
    #[must_use]
    pub fn request(word: &impl crate::RequestSource) -> Foreign {
        Foreign::said(word.request_text())
    }

    /// A child's stderr tail, read through [`crate::StderrTail`].
    #[must_use]
    pub fn stderr(tail: &crate::StderrTail) -> Foreign {
        Foreign::said(tail.text())
    }

    /// A path the OS returned or a person named ([`crate::ForeignPath`]).
    #[must_use]
    pub fn path(path: &crate::ForeignPath) -> Foreign {
        Foreign::said(path.as_path().display().to_string())
    }

    /// What a STRATEGY's code panicked with: only [`crate::StrategyPanic::catch`] and
    /// [`crate::StrategyPanic::join`] build one.
    #[must_use]
    pub fn panic(payload: &crate::StrategyPanic) -> Foreign {
        Foreign::said(payload.words())
    }

    /// A strategy's own words, read on the host side ([`crate::StrategyText`]).
    #[must_use]
    pub fn strategy(text: &crate::StrategyText) -> Foreign {
        Foreign::said(text.words())
    }

    /// The words.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Foreign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Foreign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl serde::Serialize for Foreign {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl AsParam for Foreign {
    fn as_param(&self) -> ParamValue {
        ParamValue::text(&self.0)
    }
}

impl ListItem for Foreign {}

/// A list of [`Foreign`] words as ONE `List` param: what a field that names several foreign words holds.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct ListForeign(List);

impl ListForeign {
    /// `items`, at most [`MAX_LIST_ITEMS`], then the `more` mark ([`List::of`]).
    #[must_use]
    pub fn of(items: impl IntoIterator<Item = Foreign>) -> Self {
        ListForeign(List::of(items))
    }
}

impl fmt::Display for ListForeign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for ListForeign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl AsParam for ListForeign {
    fn as_param(&self) -> ParamValue {
        self.0.as_param()
    }
}
