//! **The walk of a wire's types, by resolved path**: from a root type (the payload of a frame, pipe or journal
//! writer) to every field a serde derive would write, and what it meets on the way: each WORD field (a `String` and
//! its kin), each `serde_json::Value`, each catalog-typed field, each type with a hand `Serialize` or declared by a
//! macro, and each name it could not resolve. The refusal frame's gate
//! (`crates/vike-ops/tests/hygiene/hub_frame_words_gate.rs`) holds the result to its ledger, and
//! [`crate::frame_tables`] names the roots; this module holds no table of what exists.
//!
//! **Read from source, as `crate::errors_table` is**: the item reader of `crate::sdk::items` gives each crate's types
//! and `use` lines per module, and a field's type is followed the way the compiler would name it:
//!   * a generic parameter is its argument at the use site (`Vec<T>`, a root row's own arguments);
//!   * a bare name is the module's own type, then its `use` line, then a glob's, then the standard prelude's, then
//!     the ONE type of that name in the crate;
//!   * a path starts at `crate`, `self`, `super`, a child module, a workspace crate, any other crate, or a `use` line,
//!     and a re-export (`pub use`) is followed;
//!   * a name that fits none of these is UNRESOLVED and listed: never a guess over every candidate.
//!
//! What the walk does NOT see, each a declared limit: a field a hand `Serialize` writes otherwise (the type is
//! listed, its fields still walked; so is an `enum` a macro call names beside it, `coded_enum!(Response { .. })`); the second definition of a `cfg` pair; a `serde(with)` function's output (the
//! field's type is walked, and the function is named on its word field: [`WordField::codec`]); a discriminant or a generic default holding a comma inside `<>`; the serde attributes of
//! a type a `macro_rules!` body declares (`vike_model::events::Event`): its members are the types the macro's calls
//! in that module name, each walked as its own type.
//!
//! A type outside the workspace is a LEAF by its last name ([`leaf`]): a word, a container whose arguments are
//! walked, `serde_json::Value`, or plain data. One the tables do not hold is unresolved, so a new library type on a
//! wire is a decision, not a silence.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::errors_table::manifest_package;
use crate::sdk::items::{crate_items_and_macro_calls, pretty, tokens};

/// One word field: the type that declares it (`krate::module::Type`), its variant (empty for a struct), its name (a
/// tuple field's index), its type as written, `vike_hub_protocol::test_support::wire_text`'s `<where>` for it (the
/// serde names), the function a `serde(with)` or a `serialize_with` attribute hands it to (empty when the derive writes
/// the field itself: such a function may write a code where the type says text) and the roots that reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordField {
    pub owner: String,
    pub variant: String,
    pub field: String,
    pub written: String,
    pub site: String,
    pub codec: String,
    pub roots: BTreeSet<String>,
}

/// What [`walk_roots`] met.
#[derive(Debug, Default)]
pub struct Reach {
    /// Every word field, by `(owner, variant, field)`.
    pub words: BTreeMap<(String, String, String), WordField>,
    /// Every `serde_json::Value` field, `owner[::variant].field`, with the roots that reach it.
    pub values: BTreeMap<String, BTreeSet<String>>,
    /// Every field whose type is an `error_enum!` catalog.
    pub codes: BTreeSet<String>,
    /// Every type met with a hand `impl Serialize`, or declared by a macro call: its path, and which.
    pub hand_serializers: BTreeMap<String, String>,
    /// Every name the walk could not follow: `site: name`, and why.
    pub unresolved: BTreeMap<String, String>,
    /// Every `struct`, `enum` and `union` met: its path, the file that declares its module and its roots.
    pub types: BTreeMap<String, (String, BTreeSet<String>)>,
    /// The types the walk stopped at because the caller's `stops` names them.
    pub stopped: BTreeSet<String>,
}

/// Walk every root of `roots` (a type as a root row writes it: `vike_tradehub_client::proto::Request`, with its
/// generic arguments spelled by full path) under the repository `root`, stopping at a workspace type whose name is
/// one of `stops` (the typed kinds: their inside is the kit's business).
#[must_use]
pub fn walk_roots(root: &Path, roots: &[&str], stops: &[&str]) -> Reach {
    let mut walk = Walk {
        dirs: crate_dirs(root),
        root: root.to_path_buf(),
        crates: BTreeMap::new(),
        stops: stops.iter().map(|s| (*s).to_string()).collect(),
        reach: Reach::default(),
    };
    for written in roots {
        let Some(ty) = tokens(written).map(|t| parse_type(&t)) else {
            walk.reach.unresolved.insert(format!("(root): {written}"), "does not lex".into());
            continue;
        };
        let krate = written.split("::").next().unwrap_or_default().to_string();
        let ctx = Ctx { krate, module: String::new(), env: Rc::default() };
        let site = Site {
            owner: (*written).to_string(),
            variant: String::new(),
            field: "(root)".into(),
            written: (*written).to_string(),
            site: "(root)".into(),
            codec: String::new(),
        };
        walk.visit(&ty, &ctx, &site, written, &mut BTreeSet::new(), 0);
    }
    walk.reach
}

/// Every workspace crate's directory by the name a path names it (`vike_model`): each directory under `crates/` and
/// `crates/bridges/` whose manifest names a package.
fn crate_dirs(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    for parent in ["crates", "crates/bridges"] {
        let Ok(entries) = std::fs::read_dir(root.join(parent)) else { continue };
        for entry in entries.flatten() {
            let manifest = std::fs::read_to_string(entry.path().join("Cargo.toml")).ok();
            if let Some(name) = manifest.as_deref().and_then(manifest_package) {
                out.insert(name.replace('-', "_"), entry.path());
            }
        }
    }
    out
}

/// A type as written, as far as the walk reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Type {
    /// A path and the generic arguments of its last segment.
    Path(Vec<String>, Vec<Type>),
    /// A tuple, an array or a slice: its members.
    Group(Vec<Type>),
    /// No data a derive writes by a name: `dyn`, `impl`, a function pointer, a raw pointer, a qualified path.
    Opaque,
}

/// `+1` for `<`, `-1` for `>`, `0` otherwise.
fn angle(token: &str) -> i32 {
    match token {
        "<" => 1,
        ">" => -1,
        _ => 0,
    }
}

/// `t` split at every `separator` outside `()`, `[]`, `{}` and `<>`, empty pieces left out. After a top-level `=`
/// (a discriminant, a default) the angles are operators until the next separator.
fn split_top<'a>(t: &'a [String], separator: &str) -> Vec<&'a [String]> {
    let (mut out, mut depth, mut start, mut value) = (Vec::new(), 0i32, 0usize, false);
    for (j, token) in t.iter().enumerate() {
        match token.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "<" | ">" if !value => depth += angle(token),
            "=" if depth == 0 => value = true,
            _ => {}
        }
        if depth == 0 && token == separator {
            if j > start {
                out.push(&t[start..j]);
            }
            start = j + 1;
            value = false;
        }
    }
    if start < t.len() {
        out.push(&t[start..]);
    }
    out
}

/// The index of the token closing the bracket or angle that opens at `t[open]`, or the last index.
fn close_of(t: &[String], open: usize) -> usize {
    let mut depth = 0i32;
    for (j, token) in t.iter().enumerate().skip(open) {
        match token.as_str() {
            "(" | "[" | "{" | "<" => depth += 1,
            ")" | "]" | "}" | ">" => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    t.len().saturating_sub(1)
}

/// The type `t` spells: borrows and lifetimes dropped, a path with the arguments of its last segment.
fn parse_type(t: &[String]) -> Type {
    let lead = t.iter().take_while(|x| *x == "&" || *x == "mut" || x.starts_with('\'')).count();
    let t = &t[lead..];
    let Some(first) = t.first() else { return Type::Opaque };
    match first.as_str() {
        "(" => {
            Type::Group(split_top(&t[1..close_of(t, 0)], ",").into_iter().map(parse_type).collect())
        }
        "[" => {
            let inner = &t[1..close_of(t, 0)];
            Type::Group(
                split_top(inner, ";").first().map(|item| parse_type(item)).into_iter().collect(),
            )
        }
        "dyn" | "impl" | "fn" | "unsafe" | "extern" | "*" | "!" | "_" | "<" | "for" => Type::Opaque,
        _ => {
            let (mut segments, mut arguments, mut j) = (Vec::new(), Vec::new(), 0);
            if t[0] == "::" {
                j = 1;
            }
            while j < t.len() {
                segments.push(t[j].clone());
                j += 1;
                if t.get(j).is_some_and(|x| x == "<") {
                    let close = close_of(t, j);
                    arguments = split_top(&t[j + 1..close], ",")
                        .into_iter()
                        .filter(|a| {
                            let lifetime = a[0].starts_with('\'');
                            let value = a[0]
                                .starts_with(|c: char| c.is_ascii_digit() || c == '{' || c == '-');
                            !lifetime && !value && !a.contains(&"=".to_string())
                        })
                        .map(parse_type)
                        .collect();
                    j = close + 1;
                }
                if t.get(j).is_some_and(|x| x == "::") {
                    j += 1;
                } else {
                    break;
                }
            }
            Type::Path(segments, arguments)
        }
    }
}

/// One field of a type's declaration: its name (a tuple field's index), its `serde` attributes' tokens and its type.
struct Field {
    name: String,
    serde: Vec<String>,
    ty: Vec<String>,
}

/// One variant of an enum's declaration.
struct Variant {
    name: String,
    serde: Vec<String>,
    fields: Vec<Field>,
}

/// A `struct`'s or an `enum`'s declaration: its generic parameters' names, its `serde` attributes' tokens, and its
/// fields (a struct: one variant with no name).
struct Shape {
    parameters: Vec<String>,
    serde: Vec<String>,
    variants: Vec<Variant>,
}

/// Past the attributes at `t[i..]`: the index after them and the tokens inside every `#[serde(..)]`, a `,` between
/// two attributes.
fn attributes(t: &[String], mut i: usize) -> (usize, Vec<String>) {
    let mut serde = Vec::new();
    while t.get(i).is_some_and(|x| x == "#") && t.get(i + 1).is_some_and(|x| x == "[") {
        let close = close_of(t, i + 1);
        if t.get(i + 2).is_some_and(|x| x == "serde") && close > i + 4 {
            serde.extend_from_slice(&t[i + 4..close - 1]);
            serde.push(",".into());
        }
        i = close + 1;
    }
    (i, serde)
}

/// Past a visibility at `t[i..]` (`pub`, `pub(crate)`).
fn visibility(t: &[String], i: usize) -> usize {
    match (t.get(i).map(String::as_str), t.get(i + 1).map(String::as_str)) {
        (Some("pub"), Some("(")) => close_of(t, i + 1) + 1,
        (Some("pub"), _) => i + 1,
        _ => i,
    }
}

/// The fields `t` lists (the inside of a `{..}` when `named`, of a `(..)` otherwise).
fn fields(t: &[String], named: bool) -> Vec<Field> {
    let mut out = Vec::new();
    for (at, piece) in split_top(t, ",").into_iter().enumerate() {
        let (i, serde) = attributes(piece, 0);
        let i = visibility(piece, i);
        let (name, from) =
            if named { (piece.get(i).cloned(), i + 2) } else { (Some(at.to_string()), i) };
        if let (Some(name), Some(ty)) = (name, piece.get(from..)) {
            out.push(Field {
                name: name.trim_start_matches("r#").to_string(),
                serde,
                ty: ty.to_vec(),
            });
        }
    }
    out
}

/// The declaration `t` (an item's tokens, its attributes first) as a [`Shape`]; `None` when it is none.
fn shape(t: &[String]) -> Option<Shape> {
    let (i, serde) = attributes(t, 0);
    let mut i = visibility(t, i);
    let keyword = t.get(i)?.clone();
    i += 2;
    let mut parameters = Vec::new();
    if t.get(i).is_some_and(|x| x == "<") {
        let close = close_of(t, i);
        for parameter in split_top(&t[i + 1..close], ",") {
            match parameter[0].as_str() {
                lifetime if lifetime.starts_with('\'') => {}
                "const" => parameters.extend(parameter.get(1).cloned()),
                name => parameters.push(name.to_string()),
            }
        }
        i = close + 1;
    }
    let variants = if keyword == "enum" {
        let open = (i..t.len()).find(|&j| t[j] == "{")?;
        let mut variants = Vec::new();
        for piece in split_top(&t[open + 1..close_of(t, open)], ",") {
            let (at, serde) = attributes(piece, 0);
            let name = piece.get(at)?.clone();
            let listed = match piece.get(at + 1).map(String::as_str) {
                Some("{") => fields(&piece[at + 2..close_of(piece, at + 1)], true),
                Some("(") => fields(&piece[at + 2..close_of(piece, at + 1)], false),
                _ => Vec::new(),
            };
            variants.push(Variant { name, serde, fields: listed });
        }
        variants
    } else {
        let listed = match t.get(i).map(String::as_str) {
            Some("(") => fields(&t[i + 1..close_of(t, i)], false),
            _ => match (i..t.len()).find(|&j| t[j] == "{" || t[j] == ";") {
                Some(open) if t[open] == "{" => fields(&t[open + 1..close_of(t, open)], true),
                _ => Vec::new(),
            },
        };
        vec![Variant { name: String::new(), serde: Vec::new(), fields: listed }]
    };
    Some(Shape { parameters, serde, variants })
}

/// Whether the `serde` attribute tokens hold the bare word `flag` (`skip`, never `skip_serializing_if`).
fn serde_flag(serde: &[String], flag: &str) -> bool {
    serde
        .iter()
        .enumerate()
        .any(|(at, token)| token == flag && serde.get(at + 1).is_none_or(|next| next != "="))
}

/// The string a `serde` attribute gives `key` (`rename = "x"`).
fn serde_value(serde: &[String], key: &str) -> Option<String> {
    let at = serde.iter().position(|token| token == key)?;
    let value = serde.get(at + 2).filter(|_| serde.get(at + 1).is_some_and(|eq| eq == "="))?;
    Some(value.strip_prefix('"')?.strip_suffix('"')?.to_string())
}

/// `name` (a field's or a variant's Rust name) as a container's `rename_all` rule writes it.
fn renamed(name: &str, rule: Option<&str>, variant: bool) -> String {
    let words: Vec<String> = if variant {
        let mut words: Vec<String> = Vec::new();
        for c in name.chars() {
            if c.is_uppercase() || words.is_empty() {
                words.push(String::new());
            }
            if let Some(word) = words.last_mut() {
                word.extend(c.to_lowercase());
            }
        }
        words
    } else {
        name.split('_').map(str::to_string).collect()
    };
    let capital = |word: &String| {
        let mut chars = word.chars();
        chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
    };
    match rule {
        Some("lowercase") => words.concat(),
        Some("UPPERCASE") => words.concat().to_uppercase(),
        Some("PascalCase") => words.iter().map(capital).collect(),
        Some("camelCase") => {
            let rest: String = words.iter().skip(1).map(capital).collect();
            format!("{}{rest}", words.first().cloned().unwrap_or_default())
        }
        Some("snake_case") => words.join("_"),
        Some("SCREAMING_SNAKE_CASE") => words.join("_").to_uppercase(),
        Some("kebab-case") => words.join("-"),
        Some("SCREAMING-KEBAB-CASE") => words.join("-").to_uppercase(),
        _ => name.to_string(),
    }
}

/// What a type declared in a crate is, as the walk reads it.
#[derive(Clone)]
enum Def {
    /// A `struct`, an `enum` or a `union`: its tokens.
    Data(Vec<String>),
    /// A `type` alias: its tokens.
    Alias(Vec<String>),
    /// An `error_enum!` catalog.
    Catalog,
    /// A type another macro call declares: the macro.
    Macro(String),
    /// A type the body of a `macro_rules!` of this module declares: the macro. Its members are the types the
    /// macro's calls in that module name.
    Rules(String),
}

/// One crate, as far as the walk needs it.
#[derive(Default)]
struct Krate {
    /// Its directory, repository-relative.
    dir: String,
    /// Each type by `(module, name)`.
    types: BTreeMap<(String, String), Def>,
    /// The modules that declare a type of a name.
    by_name: BTreeMap<String, Vec<String>>,
    /// Each `use` leaf by `(module, leaf)`: the path it names.
    uses: BTreeMap<(String, String), String>,
    /// Each module's glob imports: the module paths.
    globs: BTreeMap<String, Vec<String>>,
    modules: BTreeSet<String>,
    /// The names of the types with a hand `impl Serialize`.
    hand: BTreeSet<String>,
    /// Each macro's calls by `(module, macro)`: their tokens.
    calls: BTreeMap<(String, String), Vec<String>>,
    /// A type declared as data that a macro call names too (`coded_enum!(Response { .. })` beside the `enum`), by
    /// `(module, name)`: the macro, which writes what the derive would.
    written_by: BTreeMap<(String, String), String>,
}

/// Where a type is written: its crate, its module and what its generic parameters stand for (each argument with the
/// place IT was written).
#[derive(Clone)]
struct Ctx {
    krate: String,
    module: String,
    env: Rc<BTreeMap<String, (Type, Ctx)>>,
}

/// The field a walked type sits in.
#[derive(Clone)]
struct Site {
    owner: String,
    variant: String,
    field: String,
    written: String,
    site: String,
    codec: String,
}

impl Site {
    fn label(&self) -> String {
        let variant =
            if self.variant.is_empty() { String::new() } else { format!("::{}", self.variant) };
        format!("{}{variant}.{}", self.owner, self.field)
    }
}

/// What a path names.
enum Target {
    /// A type outside the workspace (or a primitive): its path.
    External(String),
    /// A workspace type: its crate, module and name.
    Type(String, String, String),
    Unresolved(String),
}

/// Where a path starts ([`Walk::start`]).
enum Start {
    /// At the module `.1` of the crate `.0`, after `.2` of the path's segments.
    At(String, String, usize),
    /// At a `use` line: the path to follow instead, from the module `.2` of the crate `.1`.
    Follow(Vec<String>, String, String),
    /// At nothing the workspace declares: another crate's path, or a type's own member.
    Nowhere,
}

/// What a type outside the workspace is to the walk ([`leaf`]).
#[derive(Debug, PartialEq, Eq)]
enum Leaf {
    Word,
    Value,
    Container,
    Plain,
    Unknown,
}

/// The word types (the refusal frame's R6): `&str`, `Box<str>`, `Arc<str>` and `Cow<str>` are `str` inside a borrow
/// or a container, and `Path` is `PathBuf`'s borrowed form.
const WORDS: &[&str] = &["String", "str", "CompactString", "PathBuf", "Path"];

/// The standard prelude's types a bare name may be.
const PRELUDE: &[&str] = &["String", "Vec", "Option", "Box", "Result"];

/// The library types whose generic arguments are what a derive writes.
const CONTAINERS: &[&str] = &[
    "Arc",
    "ArrayVec",
    "BTreeMap",
    "BTreeSet",
    "BinaryHeap",
    "Box",
    "Cell",
    "Cow",
    "HashMap",
    "HashSet",
    "IndexMap",
    "IndexSet",
    "Map",
    "Mutex",
    "OnceCell",
    "OnceLock",
    "Option",
    "Range",
    "RangeInclusive",
    "Rc",
    "RefCell",
    "Result",
    "Reverse",
    "RwLock",
    "SmallVec",
    "Vec",
    "VecDeque",
    "Wrapping",
];

/// The primitives and the library types that hold no word.
const PLAIN: &[&str] = &[
    "bool",
    "char",
    "f32",
    "f64",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "AtomicBool",
    "AtomicU32",
    "AtomicU64",
    "AtomicUsize",
    "Bytes",
    "DateTime",
    "Decimal",
    "Duration",
    "Infallible",
    "Instant",
    "IpAddr",
    "Ipv4Addr",
    "Ipv6Addr",
    "NaiveDate",
    "NaiveDateTime",
    "NaiveTime",
    "NonZeroU8",
    "NonZeroU16",
    "NonZeroU32",
    "NonZeroU64",
    "NonZeroUsize",
    "Number",
    "Ordering",
    "PhantomData",
    "SocketAddr",
    "SystemTime",
    "Utc",
    "Uuid",
];

/// What the type at `path` outside the workspace is, by its last name.
fn leaf(path: &str) -> Leaf {
    let name = path.rsplit("::").next().unwrap_or(path);
    if WORDS.contains(&name) {
        Leaf::Word
    } else if matches!(name, "Value" | "RawValue") && path.starts_with("serde_json") {
        Leaf::Value
    } else if CONTAINERS.contains(&name) {
        Leaf::Container
    } else if PLAIN.contains(&name) {
        Leaf::Plain
    } else {
        Leaf::Unknown
    }
}

/// `module`'s parent.
fn parent(module: &str) -> String {
    module.rsplit_once("::").map_or_else(String::new, |(up, _)| up.to_string())
}

/// `module::name`, or `name` at the crate root.
fn child(module: &str, name: &str) -> String {
    if module.is_empty() { name.to_string() } else { format!("{module}::{name}") }
}

/// The walk's state.
struct Walk {
    root: PathBuf,
    dirs: BTreeMap<String, PathBuf>,
    crates: BTreeMap<String, Krate>,
    stops: BTreeSet<String>,
    reach: Reach,
}

impl Walk {
    /// Read the crate `name` on first use; `false` for a crate outside the workspace.
    fn load(&mut self, name: &str) -> bool {
        if !self.crates.contains_key(name) {
            let Some(dir) = self.dirs.get(name).cloned() else { return false };
            let mut krate = Krate {
                dir: dir
                    .strip_prefix(&self.root)
                    .unwrap_or(&dir)
                    .to_string_lossy()
                    .replace('\\', "/"),
                ..Krate::default()
            };
            krate.modules.insert(String::new());
            for item in crate_items_and_macro_calls(&dir, name) {
                let mut module = item.module.clone();
                while krate.modules.insert(module.clone()) {
                    module = parent(&module);
                }
                let mut declare = |name: &str, def: Def| {
                    let modules = krate.by_name.entry(name.to_string()).or_default();
                    if !modules.contains(&item.module) {
                        modules.push(item.module.clone());
                    }
                    let key = (item.module.clone(), name.to_string());
                    // Data and a macro call of one name, whichever the reader met first (a module's calls of one
                    // macro are ONE item, placed at the first): the data is walked, the macro is what writes it.
                    let by = match (&def, krate.types.get(&key)) {
                        (Def::Macro(by), Some(Def::Data(_) | Def::Alias(_)))
                        | (Def::Data(_) | Def::Alias(_), Some(Def::Macro(by))) => Some(by.clone()),
                        _ => None,
                    };
                    match by {
                        Some(by) => {
                            krate.written_by.insert(key.clone(), by);
                            if !matches!(def, Def::Macro(_)) {
                                krate.types.insert(key, def);
                            }
                        }
                        None => {
                            krate.types.entry(key).or_insert(def);
                        }
                    }
                };
                match item.kind {
                    "struct" | "enum" | "union" | "type" if item.owner.is_empty() => {
                        let Some(text) = tokens(&item.text) else { continue };
                        let def =
                            if item.kind == "type" { Def::Alias(text) } else { Def::Data(text) };
                        declare(&item.name, def);
                    }
                    "macro" => {
                        // `macro_rules! m { .. pub enum X { .. } .. }`: `X` is declared by `m`'s calls.
                        let Some(text) = tokens(&item.text) else { continue };
                        for at in 1..text.len() {
                            let named = text[at].starts_with(char::is_uppercase);
                            if named && matches!(text[at - 1].as_str(), "enum" | "struct") {
                                declare(&text[at], Def::Rules(item.name.clone()));
                            }
                        }
                    }
                    "macro_call" => {
                        let Some(text) = tokens(&item.text) else { continue };
                        krate
                            .calls
                            .entry((item.module.clone(), item.name.clone()))
                            .or_default()
                            .extend(text.iter().cloned());
                        let named = |at: usize| {
                            text.get(at)
                                .filter(|name| name.starts_with(char::is_uppercase))
                                .cloned()
                        };
                        for (at, token) in text.iter().enumerate() {
                            // `enum X`, `struct X`, and the first name inside a call's own brackets (`coded!(X ..)`).
                            let opens = at > 0
                                && text[at - 1] == "!"
                                && matches!(token.as_str(), "(" | "{" | "[");
                            if !opens && token != "enum" && token != "struct" {
                                continue;
                            }
                            let Some(name) = named(at + 1) else { continue };
                            if item.name == "error_enum" && token == "enum" {
                                declare(&name, Def::Catalog);
                                if text.get(at + 2).is_some_and(|w| w == "with")
                                    && let Some(ids) = named(at + 4)
                                {
                                    declare(&ids, Def::Macro("error_enum".into()));
                                }
                            } else {
                                declare(&name, Def::Macro(item.name.clone()));
                            }
                        }
                    }
                    "use" => {
                        for written in item.text.split(" | ") {
                            let path = written.rsplit("use ").next().unwrap_or_default().trim();
                            if let Some(module) = path.strip_suffix("::*") {
                                krate
                                    .globs
                                    .entry(item.module.clone())
                                    .or_default()
                                    .push(module.to_string());
                            } else {
                                krate
                                    .uses
                                    .entry((item.module.clone(), item.name.clone()))
                                    .or_insert_with(|| path.to_string());
                            }
                        }
                    }
                    "impl" => {
                        if let Some((made, of)) = item.name.split_once(" for ") {
                            let made = made.split('<').next().unwrap_or(made).trim();
                            if made.rsplit("::").next() == Some("Serialize") {
                                let of = of
                                    .trim_start_matches('&')
                                    .split('<')
                                    .next()
                                    .unwrap_or(of)
                                    .trim();
                                krate.hand.insert(of.rsplit("::").next().unwrap_or(of).to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.crates.insert(name.to_string(), krate);
        }
        true
    }

    /// Where `segments` starts from `ctx`, and every further segment that is a module: `crate`, `self`, `super`, a
    /// child module, a workspace crate, then a `use` line (followed from where it sits).
    fn start(&mut self, segments: &[String], ctx: &Ctx) -> Start {
        let first = segments[0].as_str();
        let (krate, mut module) = match first {
            "crate" => (ctx.krate.clone(), String::new()),
            "self" => (ctx.krate.clone(), ctx.module.clone()),
            "super" => (ctx.krate.clone(), parent(&ctx.module)),
            _ => {
                if !self.load(&ctx.krate) {
                    return Start::Nowhere;
                }
                let own = &self.crates[&ctx.krate];
                let below = child(&ctx.module, first);
                if own.modules.contains(&below) {
                    (ctx.krate.clone(), below)
                } else if self.dirs.contains_key(first) {
                    (first.to_string(), String::new())
                } else if let Some(path) = own.uses.get(&(ctx.module.clone(), first.to_string())) {
                    let mut followed: Vec<String> = path.split("::").map(str::to_string).collect();
                    if followed.len() == 1 && followed[0] == first {
                        return Start::Nowhere;
                    }
                    followed.extend_from_slice(&segments[1..]);
                    return Start::Follow(followed, ctx.krate.clone(), ctx.module.clone());
                } else {
                    return Start::Nowhere;
                }
            }
        };
        let mut taken = 1;
        if !self.load(&krate) {
            return Start::Nowhere;
        }
        let known = &self.crates[&krate];
        while taken + 1 < segments.len() {
            let segment = segments[taken].as_str();
            if segment == "super" {
                module = parent(&module);
            } else if known.modules.contains(&child(&module, segment)) {
                module = child(&module, segment);
            } else if let Some(path) = known.uses.get(&(module.clone(), segment.to_string())) {
                // A re-exported module (`pub use inner as outer`): follow the line from where it sits.
                let mut followed: Vec<String> = path.split("::").map(str::to_string).collect();
                followed.extend_from_slice(&segments[taken + 1..]);
                return Start::Follow(followed, krate, module);
            } else {
                break;
            }
            taken += 1;
        }
        Start::At(krate, module, taken)
    }

    /// The type `name` as the module `module` of `krate` sees it: its own, a `use` line's, a glob's. `None` when the
    /// module sees none.
    fn seen_from(&mut self, krate: &str, module: &str, name: &str, depth: usize) -> Option<Target> {
        if !self.load(krate) {
            return None;
        }
        let known = &self.crates[krate];
        let key = (module.to_string(), name.to_string());
        if known.types.contains_key(&key) {
            return Some(Target::Type(krate.to_string(), module.to_string(), name.to_string()));
        }
        let used = known.uses.get(&key).cloned();
        let globs = known.globs.get(module).cloned().unwrap_or_default();
        let ctx = Ctx { krate: krate.to_string(), module: module.to_string(), env: Rc::default() };
        if let Some(path) = used {
            let segments: Vec<String> = path.split("::").map(str::to_string).collect();
            return Some(self.resolve_in(&segments, &ctx, depth + 1, true));
        }
        let mut found: Vec<Target> = Vec::new();
        for glob in globs {
            let mut segments: Vec<String> = glob.split("::").map(str::to_string).collect();
            segments.push(name.to_string());
            if depth >= 8 {
                break;
            }
            match self.resolve_in(&segments, &ctx, depth + 1, false) {
                Target::Unresolved(_) => {}
                // A glob of another crate gives every name: only one the leaf tables know counts.
                Target::External(path) if leaf(&path) == Leaf::Unknown => {}
                target => found.push(target),
            }
        }
        let mut names: Vec<String> = found.iter().map(target_name).collect();
        names.sort();
        names.dedup();
        match names.len() {
            0 => None,
            1 => found.pop(),
            _ => Some(Target::Unresolved(format!("globs of {krate}::{module} bring in {names:?}"))),
        }
    }

    /// What `segments` names from `ctx` (the module doc's order).
    fn resolve(&mut self, segments: &[String], ctx: &Ctx, depth: usize) -> Target {
        self.resolve_in(segments, ctx, depth, true)
    }

    /// [`Self::resolve`]; `unique` off leaves out the last resort (the one type of that name in the crate), which a
    /// glob's lookup must not take.
    fn resolve_in(&mut self, segments: &[String], ctx: &Ctx, depth: usize, unique: bool) -> Target {
        if depth > 24 {
            return Target::Unresolved("a `use` chain that does not end".into());
        }
        let name = segments[segments.len() - 1].clone();
        if segments.len() == 1 {
            if PLAIN.contains(&name.as_str()) || name == "str" {
                return Target::External(name);
            }
            if let Some(target) = self.seen_from(&ctx.krate, &ctx.module, &name, depth) {
                return target;
            }
            if PRELUDE.contains(&name.as_str()) {
                return Target::External(format!("std::{name}"));
            }
            return if unique { self.only(&ctx.krate, &name) } else { Target::Unresolved(name) };
        }
        match self.start(segments, ctx) {
            Start::Follow(followed, krate, module) => {
                let from = Ctx { krate, module, env: Rc::default() };
                self.resolve_in(&followed, &from, depth + 1, unique)
            }
            Start::Nowhere
                if !matches!(segments[0].as_str(), "crate" | "self" | "super" | "Self") =>
            {
                Target::External(segments.join("::"))
            }
            Start::Nowhere => {
                Target::Unresolved(format!("`{}` starts nowhere", segments.join("::")))
            }
            Start::At(krate, module, taken) if taken + 1 == segments.len() => {
                match self.seen_from(&krate, &module, &name, depth) {
                    Some(target) => target,
                    None if unique => self.only(&krate, &name),
                    None => Target::Unresolved(name),
                }
            }
            Start::At(krate, module, taken) => Target::Unresolved(format!(
                "`{}` of {krate}::{module} is no module (an associated type?)",
                segments[taken]
            )),
        }
    }

    /// The one type named `name` in `krate`, the last resort.
    fn only(&mut self, krate: &str, name: &str) -> Target {
        self.load(krate);
        let modules =
            self.crates.get(krate).and_then(|k| k.by_name.get(name)).cloned().unwrap_or_default();
        match modules.as_slice() {
            [module] => Target::Type(krate.to_string(), module.clone(), name.to_string()),
            [] => Target::Unresolved(format!("no `use` line, glob or type of {krate} gives it")),
            many => Target::Unresolved(format!(
                "{krate} declares it {} times ({many:?}) and no `use` line picks one",
                many.len()
            )),
        }
    }

    /// The file that declares the module `module` of `krate`, as far as its path says (a `#[path]` module is its
    /// parent's file here).
    fn file_of(&self, krate: &str, module: &str) -> String {
        let dir = self.crates.get(krate).map_or_else(String::new, |k| k.dir.clone());
        let mut module = module.to_string();
        loop {
            if module.is_empty() {
                return format!("{dir}/src/lib.rs");
            }
            let below = module.replace("::", "/");
            for file in [format!("{dir}/src/{below}.rs"), format!("{dir}/src/{below}/mod.rs")] {
                if self.root.join(&file).is_file() {
                    return file;
                }
            }
            module = parent(&module);
        }
    }

    fn unresolved(&mut self, site: &Site, name: &str, why: String) {
        self.reach.unresolved.insert(format!("{}: {name}", site.label()), why);
    }

    /// Walk `ty`, written in `ctx`, sitting in `site`, for the root `root`.
    fn visit(
        &mut self,
        ty: &Type,
        ctx: &Ctx,
        site: &Site,
        root: &str,
        seen: &mut BTreeSet<String>,
        depth: usize,
    ) {
        if depth > 64 {
            return self.unresolved(
                site,
                "(depth)",
                "types nested past 64: a loop the walk did not see".into(),
            );
        }
        let (segments, arguments) = match ty {
            Type::Opaque => return,
            Type::Group(members) => {
                for member in members {
                    self.visit(member, ctx, site, root, seen, depth + 1);
                }
                return;
            }
            Type::Path(segments, arguments) => (segments, arguments),
        };
        if let [name] = segments.as_slice() {
            if name == "Self" {
                return;
            }
            if let Some((bound, written)) = ctx.env.get(name).cloned() {
                return self.visit(&bound, &written, site, root, seen, depth + 1);
            }
        }
        match self.resolve(segments, ctx, 0) {
            Target::Unresolved(why) => self.unresolved(site, &segments.join("::"), why),
            Target::External(path) => match leaf(&path) {
                Leaf::Plain => {}
                Leaf::Word => {
                    let key = (site.owner.clone(), site.variant.clone(), site.field.clone());
                    let word = self.reach.words.entry(key).or_insert_with(|| WordField {
                        owner: site.owner.clone(),
                        variant: site.variant.clone(),
                        field: site.field.clone(),
                        written: site.written.clone(),
                        site: site.site.clone(),
                        codec: site.codec.clone(),
                        roots: BTreeSet::new(),
                    });
                    word.roots.insert(root.to_string());
                }
                Leaf::Value => {
                    self.reach.values.entry(site.label()).or_default().insert(root.to_string());
                }
                Leaf::Container => {
                    for argument in arguments {
                        self.visit(argument, ctx, site, root, seen, depth + 1);
                    }
                }
                Leaf::Unknown => {
                    self.unresolved(
                        site,
                        &path,
                        "a type outside the workspace the leaf tables do not hold".into(),
                    );
                }
            },
            Target::Type(krate, module, name) => {
                let path = format!("{krate}::{}", child(&module, &name));
                if self.stops.contains(&name) {
                    self.reach.stopped.insert(path);
                    return;
                }
                let key = (module.clone(), name.clone());
                let Some(def) = self.crates.get(&krate).and_then(|k| k.types.get(&key)).cloned()
                else {
                    return self.unresolved(
                        site,
                        &path,
                        "resolved to a type its crate does not declare".into(),
                    );
                };
                let bind = |parameters: &[String]| {
                    let bound = parameters.iter().zip(arguments).map(|(parameter, argument)| {
                        (parameter.clone(), (argument.clone(), ctx.clone()))
                    });
                    Ctx {
                        krate: krate.clone(),
                        module: module.clone(),
                        env: Rc::new(bound.collect()),
                    }
                };
                match def {
                    Def::Catalog => {
                        self.reach.codes.insert(site.label());
                    }
                    Def::Macro(by) => {
                        self.reach
                            .hand_serializers
                            .entry(path)
                            .or_insert(format!("declared by `{by}!`"));
                    }
                    Def::Rules(by) => {
                        let calls = self
                            .crates
                            .get(&krate)
                            .and_then(|k| k.calls.get(&(module.clone(), by.clone())))
                            .cloned();
                        let Some(calls) = calls else {
                            return self.unresolved(
                                site,
                                &path,
                                format!("declared in `{by}!`'s body, which its module never calls"),
                            );
                        };
                        if !seen.insert(path.clone()) {
                            return;
                        }
                        let file = self.file_of(&krate, &module);
                        self.reach
                            .types
                            .entry(path)
                            .or_insert((file, BTreeSet::new()))
                            .1
                            .insert(root.to_string());
                        // Every type a call names is a member; a name that is no type (a variant) is nothing.
                        let inner = bind(&[]);
                        for name in calls.iter().filter(|name| name.starts_with(char::is_uppercase))
                        {
                            let member = vec![name.clone()];
                            let Target::Type(k, m, n) = self.resolve_in(&member, &inner, 0, false)
                            else {
                                continue;
                            };
                            // The call's own first name was read as a type it declares: it is none.
                            let own = self.crates.get(&k).and_then(|c| c.types.get(&(m, n)));
                            if matches!(own, Some(Def::Macro(call)) if *call == by) {
                                continue;
                            }
                            let member = Type::Path(member, Vec::new());
                            self.visit(&member, &inner, site, root, seen, depth + 1);
                        }
                    }
                    Def::Alias(text) => {
                        // `type Name<P> = T;`
                        let Some(equals) = text.iter().position(|token| token == "=") else {
                            return;
                        };
                        let parameters =
                            shape(&text[..equals]).map(|s| s.parameters).unwrap_or_default();
                        let end = text.len() - usize::from(text.last().is_some_and(|t| t == ";"));
                        let aliased = parse_type(&text[equals + 1..end]);
                        self.visit(&aliased, &bind(&parameters), site, root, seen, depth + 1);
                    }
                    Def::Data(text) => {
                        let written_by = self
                            .crates
                            .get(&krate)
                            .and_then(|k| k.written_by.get(&(module.clone(), name.clone())))
                            .cloned();
                        if let Some(by) = written_by {
                            self.reach
                                .hand_serializers
                                .entry(path.clone())
                                .or_insert(format!("declared by `{by}!`"));
                        }
                        if self.crates.get(&krate).is_some_and(|k| k.hand.contains(&name)) {
                            self.reach
                                .hand_serializers
                                .entry(path.clone())
                                .or_insert("a hand `impl Serialize`".into());
                        }
                        let Some(shape) = shape(&text) else {
                            return self.unresolved(
                                site,
                                &path,
                                "a declaration the walk cannot read".into(),
                            );
                        };
                        let inner = bind(&shape.parameters);
                        if !seen.insert(format!("{path}<{arguments:?}>")) {
                            return;
                        }
                        let file = self.file_of(&krate, &module);
                        self.reach
                            .types
                            .entry(path.clone())
                            .or_insert((file, BTreeSet::new()))
                            .1
                            .insert(root.to_string());
                        if let Some(into) = serde_value(&shape.serde, "into") {
                            if let Some(written) = tokens(&into) {
                                self.visit(
                                    &parse_type(&written),
                                    &inner,
                                    site,
                                    root,
                                    seen,
                                    depth + 1,
                                );
                            }
                            return;
                        }
                        let transparent = serde_flag(&shape.serde, "transparent");
                        let wire =
                            serde_value(&shape.serde, "rename").unwrap_or_else(|| name.clone());
                        let rule = serde_value(&shape.serde, "rename_all");
                        for variant in &shape.variants {
                            if serde_flag(&variant.serde, "skip")
                                || serde_flag(&variant.serde, "skip_serializing")
                            {
                                continue;
                            }
                            let is_variant = !variant.name.is_empty();
                            let held = if is_variant {
                                let said =
                                    serde_value(&variant.serde, "rename").unwrap_or_else(|| {
                                        renamed(&variant.name, rule.as_deref(), true)
                                    });
                                format!("{wire}::{said}")
                            } else {
                                wire.clone()
                            };
                            let field_rule = if is_variant {
                                serde_value(&variant.serde, "rename_all")
                            } else {
                                rule.clone()
                            };
                            for field in &variant.fields {
                                if serde_flag(&field.serde, "skip")
                                    || serde_flag(&field.serde, "skip_serializing")
                                {
                                    continue;
                                }
                                let said =
                                    serde_value(&field.serde, "rename").unwrap_or_else(|| {
                                        renamed(&field.name, field_rule.as_deref(), false)
                                    });
                                let below = Site {
                                    owner: path.clone(),
                                    variant: variant.name.clone(),
                                    field: field.name.clone(),
                                    written: pretty(&field.ty),
                                    site: format!("{held}.{said}"),
                                    codec: serde_value(&field.serde, "with")
                                        .or_else(|| serde_value(&field.serde, "serialize_with"))
                                        .unwrap_or_default(),
                                };
                                let at = if transparent { site } else { &below };
                                self.visit(
                                    &parse_type(&field.ty),
                                    &inner,
                                    at,
                                    root,
                                    seen,
                                    depth + 1,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A target as one comparable word.
fn target_name(target: &Target) -> String {
    match target {
        Target::External(path) => path.clone(),
        Target::Type(krate, module, name) => format!("{krate}::{}", child(module, name)),
        Target::Unresolved(why) => why.clone(),
    }
}
