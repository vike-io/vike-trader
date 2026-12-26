//! **An order id's text becomes a key only where it enters the core** (decision 0317: the core is handed keys, and
//! renders text only for a note, a log or a published row; it never parses back a text it rendered itself). The doors
//! are the PARSER functions ([`DOORS`]): each reads an order id's text into a key, a number or a reading of its shape,
//! wherever it is defined (the session table, the readers of an id and the scopes a key's serde reads through in
//! vike-model, the journal codec's, vike-execution's, the gateway client's, the core's own). Every reference to one,
//! outside test code, in every crate the core links or runs on its thread (vike-core's, vike-paper's and
//! vike-gatewayhub-client's, the production clients behind `CoreThread<C>`), sits in a FUNCTION of [`DOORS_OPEN`], each
//! an entry: an operator's or a reader's text, journal text, a Snapshot's, config, a venue's text id, a sender's text (a
//! foreign key's, the one form it has), a mint keying the id it was born as, or a door's own definition. A new
//! reference, one moved to another function, or a changed count fails with the table as it now stands: move the caller
//! to the key its order was filed under, or, for a true entry, add its row.
//!
//! **A door's wrapper is a door.** A row's function that takes text (a parameter of `str`, `String` or
//! `OrderClientId`) and is `pub` or a trait's method is in [`DOORS`] too, under its owner, so ITS references are
//! counted (`a_row_that_takes_text_is_a_door_itself`); a private one is its module's. A conversion's method (`From`,
//! `TryFrom`, `FromStr`) may be no row: `.into()`, `?` and `.parse()` call it unseen, and vike-model's key types
//! implement none, by type (`crates/vike-model/src/orders/client_id/key.rs`'s `AmbiguousIfConverted`). A key's serde
//! and a trade id's paper form read a text only inside a scope (`with_order_table`, the lease's), so the scope is the
//! door.
//!
//! **A reference is any spelling**: a door's name called on any receiver or path (`.door(x)`, `Self::door(x)`,
//! `<Owner>::door(x)`) or named as a value (`.filter_map(door)`, `Owner::door`); a method's name others share (`parse`,
//! `lookup`) only on a receiver with an argument (`.parse(x)`, never std's `.parse()`) or on a path to its owner. A
//! closure bound by `let` that holds a door is a door for the rest of its file, and a `macro_rules!` that holds one is
//! a door wherever it is used. A `use` that renames a door or its owner, and a `type` that aliases an owner, fail: the
//! new name would hide.
//!
//! Read from the sources at run time (comments, string and char literals, every `#[cfg(test)]` item, every test file
//! and module, and every `debug_assert!`, `debug_assert_eq!` and `debug_assert_ne!` blanked first: a debug build's
//! self-check is no door), so it costs no build and the public mirror compiles it as it is. The crates are the three
//! roots' normal dependencies by path, read from the manifests (inline, as tables, renamed), transitively. A
//! reference's function is the innermost `fn` whose body holds it (`<top>` for none: a macro's use at a file's top).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// How a door is spelled where it is referenced.
#[derive(Clone, Copy)]
enum Door {
    /// Its name wherever it stands (a call on any receiver or path, a value): a name no other item takes.
    Name,
    /// A method of `owner`: on any receiver (`.door(`, with an argument when `arg`), or on a path to `owner`.
    Method { owner: &'static str, arg: bool },
    /// An associated fn of `owner` (a type, or the module of a free fn): on a path to `owner`, or bare in the module's
    /// own file or a file whose `use` names both.
    Assoc { owner: &'static str },
}

/// The parser functions, each by its name and how it is spelled.
const DOORS: &[(&str, Door)] = &[
    // vike-model's session table: THE parse, its look-up, the foreign ids' numbers, an id's split into its parts
    ("parse", Door::Method { owner: "OrderSessions", arg: true }),
    ("parse_uncounted", Door::Name),
    ("lookup", Door::Method { owner: "OrderSessions", arg: true }),
    ("foreign", Door::Method { owner: "OrderSessions", arg: true }),
    ("foreign_key", Door::Method { owner: "OrderSessions", arg: true }),
    ("split", Door::Assoc { owner: "OrderIdKeyParts" }),
    // vike-model's readers of an id's text: its reading, its shape, a stem, a trade id's paper form
    ("parse_order_client_id", Door::Name),
    ("read_v2", Door::Name),
    ("order_client_id_readings", Door::Name),
    ("names_a_strategy", Door::Name),
    ("order_client_id_minted_by", Door::Name),
    ("order_client_id_in_session_space", Door::Name),
    ("of_text", Door::Assoc { owner: "OrderIdShape" }),
    ("given", Door::Assoc { owner: "OrderClientIdStem" }),
    ("paper_of_text", Door::Name),
    // vike-model's scopes: a key's serde, and a trade id's paper form, read a text only inside one
    ("with_order_table", Door::Name),
    ("with_order_lease", Door::Name),
    ("with_order_lease_naming", Door::Name),
    // vike-journal's codec: an id written or read as text
    ("put", Door::Assoc { owner: "order_client_id" }),
    ("put", Door::Assoc { owner: "O" }),
    ("get_key", Door::Assoc { owner: "order_client_id" }),
    // vike-execution's: a list of ids keyed at once, the engine's text verbs, a trade id's text and the seen ones'
    // seed, the reader's query, a venue order's `EXT-` key
    ("parsed", Door::Assoc { owner: "OrderKeyList" }),
    ("cancel_order", Door::Method { owner: "Engine", arg: false }),
    ("modify_order", Door::Method { owner: "Engine", arg: false }),
    ("confirm_order", Door::Method { owner: "Engine", arg: false }),
    ("read_trade_id", Door::Name),
    ("seed_seen_trade_ids", Door::Name),
    ("order", Door::Method { owner: "CoreSnapshot", arg: true }),
    ("open_order", Door::Method { owner: "CoreSnapshot", arg: true }),
    ("external_order_key", Door::Name),
    // vike-gatewayhub-client's: the ids the seam hands it as text
    ("resolve_orders", Door::Method { owner: "TradeLease", arg: true }),
    ("wire_pairs", Door::Method { owner: "TradeLease", arg: true }),
    ("prefetch_wire_ids", Door::Method { owner: "TradeLease", arg: true }),
    ("resolution_of", Door::Method { owner: "TradeLease", arg: true }),
    ("resolution_of", Door::Method { owner: "TradeLeaseShared", arg: true }),
    // vike-core's own
    ("key_of_name", Door::Name),
    ("key_lookup", Door::Name),
    ("intern_order", Door::Name),
    ("set_mount_of_name", Door::Name),
    ("set_row_of_name", Door::Name),
    ("number_of_name", Door::Name),
    ("mount_of_name", Door::Name),
    ("mount_of_name_on", Door::Name),
    ("row_of_name", Door::Name),
    ("key_of_text", Door::Name),
    ("new", Door::Assoc { owner: "RecentOrderClientIds" }),
    ("mount_by_code", Door::Name),
    ("base_owners", Door::Name),
];

/// Every function (crate `/` its `src/`-relative file `::` function) that references a door outside test code, how
/// many times, and why an id's text enters there.
const DOORS_OPEN: &[(&str, usize, &str)] = &[
    (
        "vike-core/replay/boot/from_snapshot.rs::restore_from",
        2,
        "a replay's boot restore: the Snapshot's owners, read by the journal's ids",
    ),
    (
        "vike-core/replay/entry.rs::replay_offline",
        1,
        "a replay's hash in a build before journal format 50's words: the engines' keys written as text under the table",
    ),
    ("vike-core/replay/owed.rs::mounts_by_code", 1, "a replay reads the journal's ids"),
    ("vike-core/replay/refold.rs::account_code_routes", 1, "a replay reads the journal's ids"),
    ("vike-core/replay/refold.rs::base_owners", 2, "a replay reads the journal's ids"),
    ("vike-core/replay/refold.rs::mount_by_code", 1, "a replay reads the journal's ids"),
    ("vike-core/replay/refold.rs::refold_records", 3, "a replay reads the journal's ids"),
    ("vike-core/replay/refold.rs::replay_mounts", 1, "a replay reads the journal's ids"),
    (
        "vike-core/runtime/cold/apply.rs::apply_routed_order",
        1,
        "a journal record's route key, looked up where the replay reads it",
    ),
    (
        "vike-core/runtime/apply/contingency.rs::restore_contingencies",
        3,
        "a Snapshot's contingency rows",
    ),
    (
        "vike-core/runtime/cold/submit.rs::lower_bracket",
        1,
        "a sender's bracket stem: a FOREIGN key (a stem has no intent), its text the sender's",
    ),
    (
        "vike-core/runtime/cold/assemble.rs::assemble_core",
        4,
        "boot: the ownership file's lines, the journal's owners and its late-retry ids, each keyed once, and the \
         journal's order routes",
    ),
    (
        "vike-core/runtime/cold/boot_restore.rs::rest_restored_orders",
        1,
        "a journaled registry's ids",
    ),
    (
        "vike-core/runtime/cold/boot_restore.rs::tell_lost_held_exits",
        1,
        "a lost held exit's journal id",
    ),
    (
        "vike-core/runtime/cold/execution_report.rs::minted_by_session_text",
        1,
        "a FOREIGN key's text against a session not of the generator's shape",
    ),
    (
        "vike-core/runtime/cold/write_ahead.rs::journal_owed_execution_reports",
        1,
        "the boot's owed-report window ids",
    ),
    (
        "vike-core/runtime/cold/journal_records.rs::mint_arm_id",
        1,
        "a v1 session's arm id keyed as it is born",
    ),
    (
        "vike-core/runtime/cold/journal_records.rs::mint_refusal_id",
        1,
        "a v1 session's refusal id keyed as it is born",
    ),
    ("vike-core/runtime/cold/order_facts.rs::intern_order", 1, "a door's own definition"),
    ("vike-core/runtime/cold/order_facts.rs::key_lookup", 1, "a door's own definition"),
    ("vike-core/runtime/cold/order_facts.rs::key_of_name", 1, "a door's own definition"),
    ("vike-core/runtime/cold/order_facts.rs::set_row_of_name", 1, "a door's own definition"),
    (
        "vike-core/runtime/cold/recent_order_client_ids.rs::new",
        1,
        "boot: the late-retry memory's journal ids, keyed once where the memory enters",
    ),
    (
        "vike-core/runtime/cold/reconcile_pass.rs::clear_folded_missing_fills",
        1,
        "a venue report's order-client-id-less rows: each `EXT-` id looked up once, where the report enters",
    ),
    (
        "vike-core/runtime/cold/reconcile_pass.rs::drop_orphan_position",
        1,
        "a confirm's synthesized drop: its `EXT-` id keyed as it is born",
    ),
    (
        "vike-core/runtime/cold/restore.rs::join_pass_rows",
        1,
        "a venue's wire ids for the restored orders",
    ),
    (
        "vike-core/runtime/refusals/unroutable.rs::in_minted_space_text",
        1,
        "a FOREIGN key's text against a session not of the generator's shape",
    ),
    (
        "vike-data/exec_log.rs::to_commission_correction",
        1,
        "an execution log's stored row (a file's text)",
    ),
    ("vike-data/exec_log.rs::to_fill_event", 1, "an execution log's stored row (a file's text)"),
    (
        "vike-execution/account/trade_id_ledger.rs::paper_form",
        1,
        "a trade id held as text (a venue's), read for its paper form where it enters the ledger",
    ),
    (
        "vike-execution/account/trade_id_ledger.rs::read_trade_id",
        1,
        "a trade id a Snapshot or a seed wrote as text",
    ),
    (
        "vike-execution/execution_engine/cancel_modify.rs::cancel_order",
        1,
        "a door's own definition: the engine's text verb (the core's verbs carry keys)",
    ),
    (
        "vike-execution/execution_engine/cancel_modify.rs::confirm_order",
        1,
        "a door's own definition: the engine's text verb (the core's verbs carry keys)",
    ),
    (
        "vike-execution/execution_engine/cancel_modify.rs::modify_order",
        1,
        "a door's own definition: the engine's text verb (the core's verbs carry keys)",
    ),
    (
        "vike-execution/execution_engine/mod.rs::seed_seen_trade_ids",
        1,
        "a durable source's trade ids (the replayed journal), typed once at startup",
    ),
    (
        "vike-execution/execution_engine/order_registry.rs::eq",
        2,
        "two registries of DIFFERENT tables compared: a key read under the other's (one table answers the key), \
         through a closure",
    ),
    (
        "vike-execution/execution_engine/order_registry/read.rs::share_sessions",
        1,
        "a registry built under its own table (a restore's) filed once under the core's one",
    ),
    (
        "vike-execution/execution_engine/snapshot.rs::chains_of",
        2,
        "a Snapshot's modify-chain rows (member, root), each id's text",
    ),
    ("vike-execution/execution_engine/snapshot.rs::from_snapshot", 1, "a Snapshot's registry ids"),
    (
        "vike-execution/execution_engine/snapshot.rs::sorted",
        1,
        "a Snapshot's trade ids sorted by their text under the table (cold)",
    ),
    (
        "vike-execution/order_slots.rs::parsed",
        1,
        "a door's own definition (`OrderKeyList::parsed`)",
    ),
    (
        "vike-execution/read_model/core_snapshot.rs::open_order",
        1,
        "a reader's id text (a query), looked up where it enters",
    ),
    (
        "vike-execution/read_model/core_snapshot.rs::order",
        1,
        "a reader's id text (a query), looked up where it enters",
    ),
    (
        "vike-execution/recon/resolve.rs::adoption_accept",
        1,
        "a venue order with no id of ours, keyed by its `EXT-` id where the divergence resolves",
    ),
    (
        "vike-execution/recon/resolve.rs::adoption_events",
        1,
        "a venue order with no id of ours, keyed by its `EXT-` id where the divergence resolves",
    ),
    (
        "vike-execution/recon/resolve.rs::events_for",
        2,
        "a venue report's order id text, and a venue order with no id of ours keyed by its `EXT-` id",
    ),
    (
        "vike-execution/recon/resolve.rs::external_order_key",
        1,
        "a venue's order with no id of ours, keyed by its external id",
    ),
    (
        "vike-execution/recon/resolve.rs::synth_position_legs",
        1,
        "a venue position's synthesized legs, keyed by their `EXT-` ids as they are born",
    ),
    (
        "vike-execution/recon/types/divergence.rs::v2_words",
        1,
        "an operator's note: a divergence's id read for its words (a display edge, cold)",
    ),
    (
        "vike-gatewayhub-client/proto/order_keys.rs::read_frame",
        1,
        "a trade lease's frame read under the lease's scope: its keys the peer's numbers",
    ),
    (
        "vike-gatewayhub-client/proto/order_keys.rs::write_frame",
        2,
        "a trade lease's frame written under the lease's scope: its keys as numbers",
    ),
    (
        "vike-gatewayhub-client/trade/link.rs::resolution_of",
        1,
        "the gateway client: an id the seam hands it as text, keyed where it enters the client",
    ),
    (
        "vike-gatewayhub-client/trade/link.rs::resolve_orders",
        1,
        "the gateway client: the ids the seam hands it as text, keyed where they enter the client",
    ),
    (
        "vike-gatewayhub-client/trade/link.rs::want_wire_ids",
        1,
        "the gateway client: the ids the seam hands it as text, keyed where they enter the client",
    ),
    (
        "vike-gatewayhub-client/trade/link.rs::wire_pairs",
        1,
        "the gateway client: the ids the seam hands it as text, keyed where they enter the client",
    ),
    (
        "vike-gatewayhub-client/trade/shared.rs::resolution_of",
        1,
        "the gateway client: an id the seam hands it as text, keyed where it enters the client",
    ),
    (
        "vike-journal/codec/enums.rs::put_coded",
        4,
        "the codec writing an event's ids, the ones held as text by the text's form",
    ),
    (
        "vike-journal/codec/fields.rs::<top>",
        1,
        "the codec's `order_id_impl!`, which writes an id held as text (counted at its use)",
    ),
    (
        "vike-journal/codec/fields.rs::get",
        1,
        "the codec reading an id written as text (a foreign id, an old frame) where the journal is read",
    ),
    (
        "vike-journal/codec/fields.rs::get_trade_id_text",
        1,
        "the codec reading a paper trade id's order where the journal is read",
    ),
    ("vike-journal/codec/fields.rs::put", 2, "the codec writing an id held as text"),
    (
        "vike-journal/codec/fields.rs::put_trade_id_text",
        1,
        "the codec writing a trade id held as text: its paper form read to write it as numbers",
    ),
    (
        "vike-journal/codec/order_client_id.rs::get_key",
        2,
        "the codec reading an id written as text (a foreign id, an old frame) where the journal is read",
    ),
    (
        "vike-journal/codec/order_client_id.rs::put",
        1,
        "the codec writing an id held as text: split once to write it as numbers",
    ),
    (
        "vike-journal/codec/order_client_id.rs::put_key",
        1,
        "the codec writing a FOREIGN key: its text, the one form it has",
    ),
    (
        "vike-journal/frame.rs::decode",
        1,
        "the journal's named frame, read under the reader's table",
    ),
    (
        "vike-journal/record.rs::conditionals_hash_of",
        1,
        "a replay's hash of the conditionals: their keys written as text under the table",
    ),
    (
        "vike-journal/refused_book.rs::refused_book_json",
        1,
        "a refused book's journaled ids, written as text under the table for the operator's file",
    ),
    (
        "vike-journal/writer/append.rs::in_table",
        1,
        "the journal's named frame, written under the writer's table",
    ),
    (
        "vike-model/events.rs::paper_in_scope",
        1,
        "serde: a trade id's text read under the scope's table",
    ),
    (
        "vike-model/events.rs::paper_of_text",
        1,
        "a door's own definition (`TradeId::paper_of_text`)",
    ),
    ("vike-model/orders/client_id/format.rs::given", 1, "a door's own definition"),
    ("vike-model/orders/client_id/format.rs::leg_keyed", 1, "a mint keying the id it was born as"),
    ("vike-model/orders/client_id/format.rs::mint_key", 1, "a mint keying the id it was born as"),
    ("vike-model/orders/client_id/format.rs::mint_keyed", 1, "a mint keying the id it was born as"),
    ("vike-model/orders/client_id/format.rs::names_a_strategy", 1, "a door's own definition"),
    (
        "vike-model/orders/client_id/format.rs::order_client_id_in_session_space",
        1,
        "a door's own definition",
    ),
    (
        "vike-model/orders/client_id/format.rs::order_client_id_minted_by",
        1,
        "a door's own definition",
    ),
    (
        "vike-model/orders/client_id/format.rs::order_client_id_readings",
        2,
        "a door's own definition",
    ),
    ("vike-model/orders/client_id/format.rs::parse_order_client_id", 2, "a door's own definition"),
    (
        "vike-model/orders/client_id/key.rs::deserialize",
        1,
        "serde: an id's text read under the scope's table",
    ),
    ("vike-model/orders/client_id/key.rs::foreign_key", 1, "a door's own definition"),
    ("vike-model/orders/client_id/key.rs::lookup", 1, "a door's own definition"),
    (
        "vike-model/orders/client_id/key.rs::of_row",
        1,
        "a session row's labels, read once as the row is made",
    ),
    ("vike-model/orders/client_id/key.rs::of_text", 1, "a door's own definition"),
    ("vike-model/orders/client_id/key.rs::parse", 1, "a door's own definition"),
    ("vike-model/orders/client_id/key.rs::parse_uncounted", 3, "a door's own definition"),
    (
        "vike-model/orders/client_id/key.rs::shape",
        1,
        "a door's own definition (the split's v2 arm)",
    ),
    (
        "vike-model/orders/client_id/key.rs::shape_of",
        1,
        "a FOREIGN key's shape: its sender's text, the one form it has",
    ),
    (
        "vike-model/orders/client_id/key_declarations.rs::take",
        1,
        "a peer program's declared foreign ids, keyed where the declarations enter",
    ),
    (
        "vike-model/orders/intent_rules.rs::bracket_leg_ids",
        1,
        "an intent's explicit stem (the sender's text), where the intent enters",
    ),
    (
        "vike-model/orders/intent_rules.rs::order_client_ids_brought",
        1,
        "an intent's explicit ids (the sender's text), where the intent enters",
    ),
];

/// The names of a test file or module (`tests.rs`, `testkit.rs`, `test_support/`, `testutil.rs`), and a `*_tests`
/// one: skipped.
fn is_test_name(name: &str) -> bool {
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    matches!(stem, "tests" | "test_support" | "testkit" | "testutil") || stem.ends_with("_tests")
}

/// The crates the core links or runs on its thread: vike-core's, vike-paper's and vike-gatewayhub-client's normal
/// dependencies by path, transitively (the three included), each by its package name with its directory, sorted. A
/// `vike-` dependency the manifest names with no path fails: its sources cannot be found.
fn linked() -> Vec<(String, PathBuf)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut todo: Vec<PathBuf> = ["vike-core", "vike-paper", "vike-gatewayhub-client"]
        .iter()
        .map(|root| crates.join(root))
        .collect();
    let mut seen: Vec<(String, PathBuf)> = Vec::new();
    while let Some(dir) = todo.pop() {
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).expect("read a manifest");
        let name = package_name(&manifest);
        if seen.iter().any(|(n, _)| *n == name) {
            continue;
        }
        for (dep, path) in path_dependencies(&manifest) {
            let path = path.unwrap_or_else(|| panic!("{name}'s dependency {dep} names no path"));
            todo.push(dir.join(path));
        }
        seen.push((name, dir));
    }
    seen.sort();
    seen
}

/// The `[package]` name of a manifest.
fn package_name(manifest: &str) -> String {
    let mut package = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            package = line == "[package]";
        } else if package && let Some(name) = toml_value(line, "name") {
            return name;
        }
    }
    panic!("a manifest names no package")
}

/// The string `key = "…"` gives in `spec` (the key a whole word: `path` is no part of `vike-paths`).
fn toml_value(spec: &str, key: &str) -> Option<String> {
    spec.match_indices(key).find_map(|(at, _)| {
        let word = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
        if spec[..at].chars().next_back().is_some_and(word) {
            return None;
        }
        let value = spec[at + key.len()..].trim_start().strip_prefix('=')?.trim_start();
        Some(value.strip_prefix('"')?.split('"').next()?.to_string())
    })
}

/// The normal dependencies a manifest names that are workspace crates (a `vike-` package, or one with a path): each by
/// its package name (a `package = "…"` rename's) with its `path`, inline or as a table (`[dependencies.vike-x]`),
/// a target's too.
fn path_dependencies(manifest: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut entry = |key: &str, spec: &str| {
        let package = toml_value(spec, "package").unwrap_or_else(|| key.to_string());
        let path = toml_value(spec, "path");
        if package.starts_with("vike-") || path.is_some() {
            out.push((package, path));
        }
    };
    let (mut normal, mut table): (bool, Option<(String, String)>) = (false, None);
    for line in manifest.lines().map(|l| l.split('#').next().unwrap_or_default().trim()) {
        if let Some(header) = line.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            if let Some((key, spec)) = table.take() {
                entry(&key, &spec);
            }
            // `target.'cfg(…)'.dependencies[.vike-x]` reads as its `dependencies[.vike-x]`
            let deps = match header.starts_with("target.") {
                true => header.find(".dependencies").map_or(header, |at| &header[at + 1..]),
                false => header,
            };
            normal = deps == "dependencies";
            if let Some(key) = deps.strip_prefix("dependencies.") {
                table = Some((key.to_string(), String::new()));
            }
            continue;
        }
        match (&mut table, line.split_once('=')) {
            (Some((_, spec)), _) => {
                spec.push_str(line);
                spec.push(' ');
            }
            (None, Some((key, spec))) if normal => entry(key.trim(), spec),
            _ => {}
        }
    }
    if let Some((key, spec)) = table {
        entry(&key, &spec);
    }
    out
}

/// Whether `c` may sit inside an identifier.
fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `src` with every comment, string literal and char literal blanked (a lifetime is kept).
fn strip(src: &str) -> Vec<char> {
    let b: Vec<char> = src.chars().collect();
    let n = b.len();
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| b.get(i + k) == Some(&c));
    let find = |from: usize, s: &str| (from..n).find(|&j| starts(j, s));
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let c = b[i];
        let end = if starts(i, "//") {
            Some(find(i, "\n").unwrap_or(n))
        } else if starts(i, "/*") {
            let (mut depth, mut j) = (1, i + 2);
            while j < n && depth > 0 {
                if starts(j, "/*") {
                    depth += 1;
                    j += 2;
                } else if starts(j, "*/") {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            Some(j)
        } else if (c == 'r' || (c == 'b' && b.get(i + 1) == Some(&'r')))
            && (i == 0 || !ident(b[i - 1]))
            && raw_string_open(&b, i + if c == 'b' { 2 } else { 1 })
        {
            let mut k = i + if c == 'b' { 2 } else { 1 };
            let mut hashes = 0;
            while b.get(k) == Some(&'#') {
                hashes += 1;
                k += 1;
            }
            let close: String =
                std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
            Some(find(k + 1, &close).map_or(n, |at| at + 1 + hashes))
        } else if c == '"' {
            let mut j = i + 1;
            while j < n && b[j] != '"' {
                j += if b[j] == '\\' { 2 } else { 1 };
            }
            Some(j + 1)
        } else if c == '\'' && b.get(i + 1) == Some(&'\\') {
            let from = if b.get(i + 2) == Some(&'\'') { i + 3 } else { i + 2 };
            Some(find(from, "'").map_or(n, |at| at + 1))
        } else if c == '\'' && b.get(i + 2) == Some(&'\'') {
            Some(i + 3)
        } else {
            None
        };
        match end {
            Some(end) => {
                let end = end.min(n);
                out.extend(std::iter::repeat_n(' ', end - i));
                i = end;
            }
            None => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Whether a raw string's quote opens at `k`, past its hashes.
fn raw_string_open(b: &[char], mut k: usize) -> bool {
    while b.get(k) == Some(&'#') {
        k += 1;
    }
    b.get(k) == Some(&'"')
}

/// `code` with every `#[cfg(test)]` item blanked: from the attribute to the item's `;` or its closing brace.
fn drop_test_items(mut code: Vec<char>) -> Vec<char> {
    let attr: Vec<char> = "#[cfg(test)]".chars().collect();
    let mut i = 0;
    while let Some(at) = (i..code.len()).find(|&j| code[j..].starts_with(&attr)) {
        let (mut j, mut depth, mut end) = (at + attr.len(), 0i64, code.len());
        while j < code.len() {
            match code[j] {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                '{' if depth == 0 => {
                    let mut d = 1;
                    j += 1;
                    while j < code.len() && d > 0 {
                        match code[j] {
                            '{' => d += 1,
                            '}' => d -= 1,
                            _ => {}
                        }
                        j += 1;
                    }
                    end = j;
                    break;
                }
                '{' => depth += 1,
                // the enclosing block closed: the attribute sat on its tail
                '}' if depth == 0 => {
                    end = j;
                    break;
                }
                '}' => depth -= 1,
                ';' if depth == 0 => {
                    end = j + 1;
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        blank(&mut code[at..end]);
        i = end;
    }
    code
}

/// `code` blanked, its lines kept.
fn blank(code: &mut [char]) {
    for c in code {
        if *c != '\n' {
            *c = ' ';
        }
    }
}

/// `code` with every `debug_assert!`, `debug_assert_eq!` and `debug_assert_ne!` blanked, its arguments included (a
/// debug build's check; strings and comments are blanked already, so its parentheses match). Nothing else that starts
/// so (`cfg!(debug_assertions)` guards code a release build runs too) is blanked.
fn drop_debug_asserts(mut code: Vec<char>) -> Vec<char> {
    let mut i = 0;
    while let Some(at) = (i..code.len()).find(|&j| at_debug_assert(&code, j)) {
        let Some(open) = (at..code.len()).find(|&j| code[j] == '(') else { break };
        let end = closing(&code, open);
        blank(&mut code[at..end]);
        i = end;
    }
    code
}

/// Whether `debug_assert!`, `debug_assert_eq!` or `debug_assert_ne!` starts at `j` of `code`.
fn at_debug_assert(code: &[char], j: usize) -> bool {
    if code[j] != 'd' || (j > 0 && ident(code[j - 1])) {
        return false;
    }
    let is = |m: &str| m.chars().enumerate().all(|(k, c)| code.get(j + k) == Some(&c));
    is("debug_assert!") || is("debug_assert_eq!") || is("debug_assert_ne!")
}

/// Just past where the bracket that opens at `open` closes (brackets of every kind counted), or the end.
fn closing(code: &[char], open: usize) -> usize {
    let mut depth = 0i64;
    for (j, &c) in code.iter().enumerate().skip(open) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// Just past the generics `<…>` that open at `at` (an `->` is no bracket).
fn past_angles(code: &[char], at: usize) -> usize {
    let mut depth = 0i64;
    for j in at..code.len() {
        match code[j] {
            '<' => depth += 1,
            '>' if j > 0 && code[j - 1] == '-' => {}
            '>' => {
                depth -= 1;
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// The last char of `code` before `at` that is no whitespace.
fn prev_non_ws(code: &[char], at: usize) -> Option<usize> {
    code[..at].iter().rposition(|c| !c.is_whitespace())
}

/// The first char of `code` from `from` on that is no whitespace.
fn next_non_ws(code: &[char], from: usize) -> Option<usize> {
    code.get(from..)?.iter().position(|c| !c.is_whitespace()).map(|k| from + k)
}

/// The word of `code` that ends before `at`, past the whitespace between.
fn word_before(code: &[char], at: usize) -> String {
    let end = prev_non_ws(code, at).map_or(0, |i| i + 1);
    let start = code[..end].iter().rposition(|&c| !ident(c)).map_or(0, |i| i + 1);
    code[start..end].iter().collect()
}

/// Whether `code[s..e]` is the word `w`.
fn is(code: &[char], (s, e): (usize, usize), w: &str) -> bool {
    code[s..e].iter().copied().eq(w.chars())
}

/// The `fn` items of `code`: where each starts, and its name.
fn fns(code: &[char]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for at in 0..code.len().saturating_sub(2) {
        let is_fn = code[at] == 'f'
            && code[at + 1] == 'n'
            && code[at + 2].is_whitespace()
            && (at == 0 || !ident(code[at - 1]));
        if !is_fn {
            continue;
        }
        let name: String = code[at + 2..]
            .iter()
            .skip_while(|c| c.is_whitespace())
            .take_while(|&&c| ident(c))
            .collect();
        if !name.is_empty() {
            found.push((at, name));
        }
    }
    found
}

/// The path segment a type's text names last: `Engine` of `Engine<C>`, `Debug` of `std::fmt::Debug`.
fn last_segment(text: &str) -> String {
    let text = text.trim_start().trim_start_matches('&').trim_start();
    let text = text.strip_prefix("dyn ").unwrap_or(text).trim_start();
    let mut path = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if ident(c) {
            path.push(c);
        } else if c == ':' && chars.peek() == Some(&':') {
            chars.next();
            path.push_str("::");
        } else {
            break;
        }
    }
    path.rsplit("::").next().unwrap_or_default().to_string()
}

/// Where the word `w` stands whole in `text`, the first time.
fn word_at(text: &str, w: &str) -> Option<usize> {
    text.match_indices(w).map(|(at, _)| at).find(|&at| {
        !text[..at].chars().next_back().is_some_and(ident)
            && !text[at + w.len()..].chars().next().is_some_and(ident)
    })
}

/// An `impl` or `trait` block: where its braces open and close, the type it is for (a trait: itself), and the trait
/// it implements or is (`None` for an inherent impl).
struct Block {
    open: usize,
    close: usize,
    self_type: String,
    of_trait: Option<String>,
}

/// One source file, ready to scan.
struct Source {
    /// The code, with comments, strings, test items and debug checks blanked.
    code: Vec<char>,
    /// Every identifier: where it starts and ends.
    idents: Vec<(usize, usize)>,
    /// Every `use` item: from its keyword to its `;`.
    uses: Vec<(usize, usize)>,
    blocks: Vec<Block>,
    /// The module the file is (`order_client_id` of `order_client_id.rs`, a `mod.rs`'s directory).
    module: String,
}

impl Source {
    /// `src`, the file of `module`; `None` for a test file (`#![cfg(test)]`).
    fn read(src: &str, module: &str) -> Option<Source> {
        let code = strip(src);
        if code.iter().collect::<String>().contains("#![cfg(test)]") {
            return None;
        }
        let code = drop_debug_asserts(drop_test_items(code));
        let mut idents = Vec::new();
        let mut i = 0;
        while i < code.len() {
            if !ident(code[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < code.len() && ident(code[i]) {
                i += 1;
            }
            if !code[start].is_ascii_digit() {
                idents.push((start, i));
            }
        }
        let uses = idents
            .iter()
            .filter(|&&(s, e)| {
                is(&code, (s, e), "use") && code.get(e).is_some_and(|c| c.is_whitespace())
            })
            .map(|&(s, _)| (s, (s..code.len()).find(|&j| code[j] == ';').unwrap_or(code.len())))
            .collect();
        let blocks = blocks(&code, &idents);
        Some(Source { code, idents, uses, blocks, module: module.to_string() })
    }

    fn word(&self, (s, e): (usize, usize)) -> String {
        self.code[s..e].iter().collect()
    }

    fn in_use(&self, at: usize) -> bool {
        self.uses.iter().any(|&(s, e)| s <= at && at < e)
    }

    /// Whether a `use` of this file names both `owner` and `name`.
    fn imports(&self, owner: &str, name: &str) -> bool {
        self.uses.iter().any(|&(s, e)| {
            let words: Vec<(usize, usize)> =
                self.idents.iter().copied().filter(|&(a, _)| s <= a && a < e).collect();
            words.iter().any(|&w| is(&self.code, w, owner))
                && words.iter().any(|&w| is(&self.code, w, name))
        })
    }

    /// The innermost `impl` or `trait` block that holds `at`.
    fn block_at(&self, at: usize) -> Option<&Block> {
        self.blocks.iter().filter(|b| b.open < at && at < b.close).max_by_key(|b| b.open)
    }

    /// Whether the path segment that ends before `colons` (the first `:` of a `::`) is `owner`: by its name, as
    /// `Self` in `owner`'s block, or inside `<…>` (`<owner>`, `<owner as Trait>`).
    fn names_owner(&self, colons: usize, owner: &str) -> bool {
        let code = &self.code;
        let Some(q) = prev_non_ws(code, colons) else { return false };
        if code[q] == '>' {
            let mut depth = 0i64;
            let mut k = q;
            loop {
                match code[k] {
                    '>' => depth += 1,
                    '<' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                if k == 0 {
                    return false;
                }
                k -= 1;
            }
            let inner: String = code[k + 1..q].iter().collect();
            return inner.split(|c: char| !ident(c)).any(|w| w == owner);
        }
        let segment = word_before(code, colons);
        segment == owner
            || (segment == "Self" && self.block_at(colons).is_some_and(|b| b.self_type == owner))
    }

    /// Whether the identifier at `at` (the name `name` of door `door`) references the door: not its definition, not
    /// inside a `use`, and spelled as the door is.
    fn refers(&self, at: (usize, usize), name: &str, door: Door) -> bool {
        let code = &self.code;
        let (s, e) = at;
        if self.in_use(s) || word_before(code, s) == "fn" {
            return false;
        }
        let before = prev_non_ws(code, s);
        let after = next_non_ws(code, e);
        if after.is_some_and(|n| code[n] == '!') {
            return false;
        }
        let dot = before.is_some_and(|p| code[p] == '.');
        let path = before.filter(|&p| p > 0 && code[p] == ':' && code[p - 1] == ':');
        match (door, path) {
            (Door::Name, _) => true,
            (Door::Method { owner, .. } | Door::Assoc { owner }, Some(p)) => {
                self.names_owner(p - 1, owner)
            }
            (Door::Method { arg, .. }, None) if dot => {
                let Some(open) = after.filter(|&n| code[n] == '(') else { return false };
                !arg || next_non_ws(code, open + 1).is_some_and(|k| code[k] != ')')
            }
            (Door::Method { owner, .. } | Door::Assoc { owner }, None) => {
                !dot && (self.module == owner || self.imports(owner, name))
            }
        }
    }

    /// Each `let NAME = |…| …;` (a `move` one too): its name, and where its initializer starts and ends.
    fn let_closures(&self) -> Vec<(String, usize, usize)> {
        let code = &self.code;
        let mut out = Vec::new();
        for (i, &(s, e)) in self.idents.iter().enumerate() {
            if !is(code, (s, e), "let") {
                continue;
            }
            let mut k = i + 1;
            if self.idents.get(k).is_some_and(|&w| is(code, w, "mut")) {
                k += 1;
            }
            let Some(&(name_at, name_end)) = self.idents.get(k) else { continue };
            if !code[e..name_at]
                .iter()
                .all(|c| c.is_whitespace() || *c == 'm' || *c == 'u' || *c == 't')
            {
                continue;
            }
            let Some(eq) = (name_end..code.len()).find(|&j| code[j] == '=' || code[j] == ';')
            else {
                continue;
            };
            if code[eq] != '=' {
                continue;
            }
            let mut bar = next_non_ws(code, eq + 1).unwrap_or(code.len());
            if code[bar..].starts_with(&['m', 'o', 'v', 'e'])
                && !code.get(bar + 4).copied().is_some_and(ident)
            {
                bar = next_non_ws(code, bar + 4).unwrap_or(code.len());
            }
            if code.get(bar) != Some(&'|') {
                continue;
            }
            let mut depth = 0i64;
            let end = (eq..code.len())
                .find(|&j| match code[j] {
                    '(' | '[' | '{' => {
                        depth += 1;
                        false
                    }
                    ')' | ']' | '}' if depth == 0 => true,
                    ')' | ']' | '}' => {
                        depth -= 1;
                        false
                    }
                    ';' => depth == 0,
                    _ => false,
                })
                .unwrap_or(code.len());
            out.push((self.word((name_at, name_end)), eq, end));
        }
        out
    }

    /// Each `macro_rules!`: its name, and where its body opens and closes.
    fn macro_bodies(&self) -> Vec<(String, usize, usize)> {
        let code = &self.code;
        let mut out = Vec::new();
        for (i, &w) in self.idents.iter().enumerate() {
            if !is(code, w, "macro_rules") || next_non_ws(code, w.1).is_none_or(|n| code[n] != '!')
            {
                continue;
            }
            let Some(&name) = self.idents.get(i + 1) else { continue };
            let Some(open) = next_non_ws(code, name.1).filter(|&o| "{([".contains(code[o])) else {
                continue;
            };
            out.push((self.word(name), open, closing(code, open)));
        }
        out
    }

    /// Where this file references a door, each once: a name of [`DOORS`] spelled as its door is, a macro of `macros`
    /// used, and a `let` closure that holds one, after it.
    fn references(&self, macros: &BTreeSet<String>) -> BTreeSet<usize> {
        let code = &self.code;
        let mut hits = BTreeSet::new();
        for &(s, e) in &self.idents {
            let word = &code[s..e];
            let named = |n: &str| n.len() == word.len() && n.chars().eq(word.iter().copied());
            let door = DOORS.iter().any(|&(n, d)| named(n) && self.refers((s, e), n, d));
            if door || (macros.iter().any(|m| named(m)) && self.uses_macro((s, e))) {
                hits.insert(s);
            }
        }
        let closures = self.let_closures();
        let mut held: Vec<&str> = Vec::new();
        loop {
            let grown: Vec<&(String, usize, usize)> = closures
                .iter()
                .filter(|(n, from, to)| {
                    !held.contains(&n.as_str()) && hits.range(*from..*to).next().is_some()
                })
                .collect();
            if grown.is_empty() {
                return hits;
            }
            for (name, _, to) in grown {
                held.push(name);
                for &w in self.idents.iter().filter(|&&(s, _)| s >= *to) {
                    if is(code, w, name) && self.refers(w, name, Door::Name) {
                        hits.insert(w.0);
                    }
                }
            }
        }
    }

    /// Whether the identifier at `at` is a macro's use (`name!`), not its `macro_rules!` definition.
    fn uses_macro(&self, (s, e): (usize, usize)) -> bool {
        let code = &self.code;
        next_non_ws(code, e).is_some_and(|n| code[n] == '!')
            && !prev_non_ws(code, s)
                .is_some_and(|p| code[p] == '!' && word_before(code, p) == "macro_rules")
    }

    /// `hits` by the function each sits in (the innermost `fn` whose body holds it, `<top>` for none), sorted.
    fn calls(&self, hits: &BTreeSet<usize>) -> Vec<(String, usize)> {
        let spans = fn_spans(&self.code);
        let mut calls: BTreeMap<String, usize> = BTreeMap::new();
        for &h in hits {
            let within = innermost(&spans, h).map_or("<top>", |(_, _, n)| n.as_str());
            *calls.entry(within.to_string()).or_default() += 1;
        }
        calls.into_iter().collect()
    }

    /// The doors and owners a `use` renames (`as p`; `as _` binds no name), and the owners a `type` aliases.
    fn renamed(&self) -> Vec<String> {
        let code = &self.code;
        let owners: BTreeSet<&str> = DOORS
            .iter()
            .filter_map(|&(_, d)| match d {
                Door::Name => None,
                Door::Method { owner, .. } | Door::Assoc { owner } => Some(owner),
            })
            .collect();
        let watched = |w: &str| owners.contains(w) || DOORS.iter().any(|&(n, _)| n == w);
        let mut out = Vec::new();
        for w in self.idents.windows(3) {
            let as_bound = is(code, w[1], "as") && !is(code, w[2], "_");
            if self.in_use(w[0].0) && as_bound && watched(&self.word(w[0])) {
                out.push(self.word(w[0]));
            }
        }
        for w in self.idents.windows(2) {
            if !is(code, w[0], "type") {
                continue;
            }
            let Some(eq) = next_non_ws(code, w[1].1).filter(|&n| code[n] == '=') else { continue };
            let end = (eq..code.len()).find(|&j| code[j] == ';').unwrap_or(code.len());
            let aliased = last_segment(&code[eq + 1..end].iter().collect::<String>());
            if owners.contains(aliased.as_str()) {
                out.push(aliased);
            }
        }
        out
    }

    /// What the rule reads of the `fn name` that starts at `at` (its span's `end`): its parameters, generics and
    /// `where` bounds for text.
    fn def(&self, (at, end, name): &(usize, usize, String)) -> Def {
        let code = &self.code;
        let line = code[..*at].iter().rposition(|&c| c == '\n').map_or(0, |k| k + 1);
        let head: String = code[line..*at].iter().collect();
        let named = next_non_ws(code, at + 2).unwrap_or(at + 2) + name.len();
        let mut generics = String::new();
        let mut from = named;
        if let Some(lt) = next_non_ws(code, named).filter(|&n| code[n] == '<') {
            from = past_angles(code, lt);
            generics = code[lt + 1..from.saturating_sub(1).max(lt + 1)].iter().collect();
        }
        let open = (from..code.len()).find(|&j| code[j] == '(').unwrap_or(code.len());
        let close = closing(code, open).saturating_sub(1).max(open);
        let params: String = code[(open + 1).min(close)..close].iter().collect();
        let tail: String = code[close.min(*end)..*end].iter().collect();
        let tail = tail.split('{').next().unwrap_or_default();
        let bounds = word_at(tail, "where").map_or("", |w| &tail[w + "where".len()..]);
        let block = self.block_at(*at);
        Def {
            public: head.split(|c: char| !ident(c)).any(|w| w == "pub"),
            of_trait: block.and_then(|b| b.of_trait.clone()),
            owner: block.map_or_else(|| self.module.clone(), |b| b.self_type.clone()),
            takes_text: takes_text(&params) || takes_text(&generics) || takes_text(bounds),
        }
    }
}

/// Each `fn` item of `code`: where it starts, where its body (or its `;`) ends, and its name.
fn fn_spans(code: &[char]) -> Vec<(usize, usize, String)> {
    fns(code)
        .into_iter()
        .map(|(at, name)| {
            let mut depth = 0i64;
            let end = (at..code.len())
                .find_map(|j| match code[j] {
                    '(' | '[' => {
                        depth += 1;
                        None
                    }
                    ')' | ']' => {
                        depth -= 1;
                        None
                    }
                    ';' if depth == 0 => Some(j + 1),
                    '{' if depth == 0 => Some(closing(code, j)),
                    _ => None,
                })
                .unwrap_or(code.len());
            (at, end, name)
        })
        .collect()
}

/// The innermost `fn` of `spans` that holds `at`.
fn innermost(spans: &[(usize, usize, String)], at: usize) -> Option<&(usize, usize, String)> {
    spans.iter().filter(|(s, e, _)| *s < at && at < *e).max_by_key(|(s, ..)| *s)
}

/// The `impl` and `trait` blocks of `code`.
fn blocks(code: &[char], idents: &[(usize, usize)]) -> Vec<Block> {
    let mut out = Vec::new();
    for &(s, e) in idents {
        let is_impl = is(code, (s, e), "impl");
        if !is_impl && !is(code, (s, e), "trait") {
            continue;
        }
        // an item's keyword, not `impl Trait` in a type or a bound
        let item = prev_non_ws(code, s)
            .is_none_or(|p| matches!(code[p], '}' | ';' | '{' | ']' | ')'))
            || matches!(word_before(code, s).as_str(), "pub" | "unsafe" | "default" | "auto");
        let Some(open) = (e..code.len()).find(|&j| code[j] == '{' || code[j] == ';') else {
            continue;
        };
        if !item || code[open] == ';' {
            continue;
        }
        let mut from = next_non_ws(code, e).unwrap_or(open).min(open);
        if is_impl && code[from] == '<' {
            from = past_angles(code, from).min(open);
        }
        let header: String = code[from..open].iter().collect();
        let header = word_at(&header, "where").map_or(header.as_str(), |at| &header[..at]);
        // `for` names the type a trait impl is for (`for<'a>` is a bound's)
        let trait_for = header.match_indices("for").map(|(at, _)| at).find(|&at| {
            !header[..at].chars().next_back().is_some_and(ident)
                && !header[at + 3..].chars().next().is_some_and(ident)
                && !header[at + 3..].trim_start().starts_with('<')
        });
        let (self_type, of_trait) = match (is_impl, trait_for) {
            (true, Some(at)) => {
                (last_segment(&header[at + 3..]), Some(last_segment(&header[..at])))
            }
            (true, None) => (last_segment(header), None),
            (false, _) => (last_segment(header), Some(last_segment(header))),
        };
        out.push(Block { open, close: closing(code, open), self_type, of_trait });
    }
    out
}

/// What the rule reads of a function's definition.
struct Def {
    public: bool,
    /// The trait it is a method of: implemented (`impl Trait for …`) or declared (`trait Trait`).
    of_trait: Option<String>,
    /// The type its block is for, or its file's module for a free fn.
    owner: String,
    takes_text: bool,
}

/// The pieces of `text` split at its commas outside every bracket.
fn top_level(text: &str) -> Vec<String> {
    let (mut out, mut piece, mut depth, mut last) = (Vec::new(), String::new(), 0i64, ' ');
    for c in text.chars() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            '>' if last == '-' => {}
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut piece));
                last = c;
                continue;
            }
            _ => {}
        }
        piece.push(c);
        last = c;
    }
    out.push(piece);
    out
}

/// Whether a parameter list takes an order id's text: a parameter whose type names `str`, `String` or `OrderClientId`
/// (a function is no text: `lot_of: &dyn Fn(&str) -> Option<f64>`).
fn takes_text(params: &str) -> bool {
    top_level(params).iter().any(|param| {
        let chars: Vec<char> = param.chars().collect();
        let colon = (0..chars.len()).find(|&i| {
            chars[i] == ':' && chars.get(i + 1) != Some(&':') && (i == 0 || chars[i - 1] != ':')
        });
        let Some(colon) = colon else { return false };
        let ty: String = chars[colon + 1..].iter().collect();
        let words: Vec<&str> = ty.split(|c: char| !ident(c)).collect();
        !words.iter().any(|w| matches!(*w, "Fn" | "FnMut" | "FnOnce"))
            && words.iter().any(|w| matches!(*w, "str" | "String" | "OrderClientId"))
    })
}

/// The module a `src/`-relative file is: its stem, or a `mod.rs`'s directory.
fn module_of(rel: &str) -> String {
    let mut parts: Vec<&str> = rel.split('/').collect();
    let file = parts.pop().unwrap_or_default();
    match file.strip_suffix(".rs") {
        Some("mod") => parts.pop().unwrap_or_default().to_string(),
        Some(stem) => stem.to_string(),
        None => file.to_string(),
    }
}

/// Every source file under `dir` outside test code, as (`krate/` its `src/`-relative path, its scan).
fn walk(krate: &str, root: &Path, dir: &Path, found: &mut Vec<(String, Source)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("read the crate's sources")
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if is_test_name(&name) {
            continue;
        }
        if path.is_dir() {
            walk(krate, root, &path, found);
            continue;
        }
        if !name.ends_with(".rs") {
            continue;
        }
        let src = std::fs::read_to_string(&path).expect("read a source file");
        let rel = path.strip_prefix(root).expect("under src");
        let rel: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect();
        let rel = rel.join("/");
        if let Some(scan) = Source::read(&src, &module_of(&rel)) {
            found.push((format!("{krate}/{rel}"), scan));
        }
    }
}

/// The macros that hold a door, through one another: each a door wherever it is used.
fn wrapping_macros(sources: &[&Source]) -> BTreeSet<String> {
    let mut macros = BTreeSet::new();
    loop {
        let before = macros.len();
        for src in sources {
            let hits = src.references(&macros);
            for (name, open, close) in src.macro_bodies() {
                if hits.range(open..close).next().is_some() {
                    macros.insert(name);
                }
            }
        }
        if macros.len() == before {
            return macros;
        }
    }
}

/// The door references of one file's `src`, by function: its own macros counted at their uses.
fn door_calls(src: &str) -> Vec<(String, usize)> {
    let Some(scan) = Source::read(src, "") else { return Vec::new() };
    let macros = wrapping_macros(&[&scan]);
    scan.calls(&scan.references(&macros))
}

/// Every scanned file of `crates` ([`linked`]).
fn scanned(crates: &[(String, PathBuf)]) -> Vec<(String, Source)> {
    let mut found = Vec::new();
    for (krate, dir) in crates {
        let src = dir.join("src");
        walk(krate, &src, &src, &mut found);
    }
    found
}

#[test]
fn an_order_ids_text_is_keyed_only_where_it_enters() {
    let crates = linked();
    let sources = scanned(&crates);
    let names: Vec<&str> = crates.iter().map(|(n, _)| n.as_str()).collect();
    assert!(
        [
            "vike-core",
            "vike-execution",
            "vike-journal",
            "vike-model",
            "vike-paper",
            "vike-gatewayhub-client"
        ]
        .iter()
        .all(|c| names.contains(c)),
        "PREMISE: the scan reads the crates the core links and the clients it runs: {names:?}"
    );
    let scans: Vec<&Source> = sources.iter().map(|(_, s)| s).collect();
    let macros = wrapping_macros(&scans);
    let mut found = Vec::new();
    let mut renames = Vec::new();
    for (file, src) in &sources {
        for (within, calls) in src.calls(&src.references(&macros)) {
            found.push((format!("{file}::{within}"), calls));
        }
        renames.extend(src.renamed().into_iter().map(|name| format!("{file}: {name}")));
    }
    assert!(
        renames.is_empty(),
        "a `use` renames a door or its owner, or a `type` aliases an owner: the new name hides from this scan, so \
         name it as it is\n{renames:#?}"
    );
    found.sort();
    let mut open: Vec<(String, usize)> =
        DOORS_OPEN.iter().map(|&(at, calls, _)| (at.to_string(), calls)).collect();
    open.sort();
    let table: Vec<String> =
        found.iter().map(|(at, calls)| format!("(\"{at}\", {calls}, \"…\"),")).collect();
    assert_eq!(
        found,
        open,
        "a text door's callers moved: a core path must ask by the key its order was filed under; a true entry gets \
         its row. The callers now:\n{}",
        table.join("\n")
    );
}

/// The rule that makes a wrapper a door: a row's function (one that references a door) that takes text and is `pub`
/// or a trait's method is in [`DOORS`] under its owner (its references are then counted), and none is a conversion's
/// method.
#[test]
fn a_row_that_takes_text_is_a_door_itself() {
    let sources = scanned(&linked());
    let scans: Vec<&Source> = sources.iter().map(|(_, s)| s).collect();
    let macros = wrapping_macros(&scans);
    let mut wrong = Vec::new();
    for (file, src) in &sources {
        let spans = fn_spans(&src.code);
        let rows: BTreeSet<usize> = src
            .references(&macros)
            .iter()
            .filter_map(|&h| innermost(&spans, h))
            .map(|f| f.0)
            .collect();
        for span in spans.iter().filter(|f| rows.contains(&f.0)) {
            let (def, function) = (src.def(span), span.2.as_str());
            let covered = DOORS.iter().any(|&(n, d)| {
                n == function
                    && match d {
                        Door::Name => true,
                        Door::Method { owner, .. } | Door::Assoc { owner } => def.owner == owner,
                    }
            });
            if matches!(def.of_trait.as_deref(), Some("From" | "TryFrom" | "FromStr")) {
                wrong.push(format!(
                    "{file}::{function}: a conversion's method (`.into()`, `?`, `.parse()` call it unseen)"
                ));
            } else if def.takes_text && (def.public || def.of_trait.is_some()) && !covered {
                wrong.push(format!(
                    "{file}::{function}: takes text, so it is a door of `{}`",
                    def.owner
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "a door's wrapper is a door:\n{wrong:#?}");
}

/// The scan counts calls by their function, not definitions, comments, strings, test items or a debug check.
#[test]
fn the_scan_counts_a_call_and_nothing_else() {
    let src = r#####"
        fn key_of_name(&self) {}
        pub fn parsed(sessions: &OrderSessions) {}
        // self.key_of_name("in a comment")
        /* self.key_lookup(x) /* nested */ self.intern_order(y) */
        const S: &str = "self.key_of_name(z)";
        const R: &str = r#"self.key_lookup(w)"#;
        const C: char = '"';
        fn f<'a>(x: &'a str) { self.key_of_name(x); self.key_lookup(y); }
        #[cfg(test)]
        fn t() { self.key_lookup(x); }
        #[cfg(test)]
        mod m;
        fn g() {
            debug_assert_eq!(self.key_lookup(a), Some(key), "a check (with a paren)");
            debug_assert!(parse_order_client_id(b).is_none());
            table
                .parse(x);
            let n: u64 = "1".parse().unwrap();
            let m = s.parse::<u64>();
            let l = AccountLabel::parse(w);
        }
        fn h() -> Option<Reading> {
            if cfg!(debug_assertions) { OrderKeyList::parsed(&t, &c); }
            let paper = TradeId::paper_of_text(x, t);
            return parse_order_client_id(x)
        }
    "#####;
    let want = [("f".to_string(), 2), ("g".to_string(), 1), ("h".to_string(), 3)];
    assert_eq!(
        door_calls(src),
        want,
        "`f`'s two; `g`'s parse over two lines on any binding, not std's nor another type's; `h`'s three, a \
         release build's `cfg!` and a `return` kept, `paper_of_text(` once"
    );
    assert!(door_calls("#![cfg(test)]\nfn f() { key_of_name(x); }").is_empty(), "a test file");
    assert!(
        is_test_name("tests.rs")
            && is_test_name("test_support")
            && is_test_name("order_tests.rs")
            && is_test_name("testutil.rs")
    );
    assert!(!is_test_name("order_slots.rs"), "a source file");
}

/// Every spelling of a reference is counted where it is written: `Self::` in the owner's impl (not another type's),
/// `<Owner>::`, a door named as a value, a closure that holds one, and a macro that holds one, at each use.
#[test]
fn the_scan_counts_every_spelling_of_a_reference() {
    let src = r#####"
        macro_rules! keyed {
            ($s:expr, $t:expr) => {
                $s.parse($t)
            };
        }
        use vike_model::orders::client_id::parse_order_client_id;
        impl OrderSessions {
            fn a(&self, t: &str) -> OrderIdKey { Self::parse(self, t) }
        }
        impl AccountLabel {
            fn b(t: &str) -> Self { Self::parse(t) }
        }
        fn c(ids: &[&str], s: &OrderSessions) {
            let readings: Vec<_> = ids.iter().copied().filter_map(parse_order_client_id).collect();
            let keys: Vec<_> = ids.iter().map(|t| <OrderSessions>::parse(s, t)).collect();
            let named = OrderSessions::parse;
        }
        fn d(s: &OrderSessions) {
            let key = |t: &str| s.parse(t);
            key("a");
            let again = key;
        }
        fn e(s: &OrderSessions) {
            keyed!(s, "a");
            keyed!(s, "b");
        }
    "#####;
    let want =
        [("<top>", 1), ("a", 1), ("c", 3), ("d", 3), ("e", 2)].map(|(f, n)| (f.to_string(), n));
    assert_eq!(
        door_calls(src),
        want,
        "the macro's body, then its two uses; `Self::parse` in `OrderSessions`' impl only; a value, `<Owner>::` and a \
         path value; the closure's body and its two references; the import is no call"
    );

    let renaming = Source::read(
        "use vike_model::orders::client_id::parse_order_client_id as p;\nuse x::OrderSessions as Table;\n\
         use base64::Engine as _;\ntype S = vike_model::orders::client_id::OrderSessions;\ntype E = Engine<C>;",
        "",
    )
    .expect("a source");
    assert_eq!(
        renaming.renamed(),
        ["parse_order_client_id", "OrderSessions", "OrderSessions", "Engine"],
        "two renames (`as _` binds no name) and two aliases"
    );
}

/// What the rule reads of a definition: its visibility, its trait, its owner, and whether it takes text (by a
/// parameter, a generic's bound or a `where` bound).
#[test]
fn the_rule_reads_a_definition() {
    let src = Source::read(
        "impl<C: Client> Engine<C> {\n    pub(crate) fn k(&self, t: &OrderClientId) {}\n}\n\
         impl From<&str> for Thing {\n    fn from(s: &str) -> Thing { Thing }\n}\n\
         fn m(lot_of: &dyn Fn(&str) -> Option<f64>, (a, b): (u8, &str)) {}\n\
         pub fn n<F: Fn(&str) -> u8>(f: F, n: u64) {}\n\
         pub fn o<I: IntoIterator<Item = String>>(ids: I) {}\n\
         pub fn p<I>(ids: I) -> Vec<u8> where I: IntoIterator<Item = String> { Vec::new() }\n\
         pub fn q(ids: impl IntoIterator<Item = String>) {}\n",
        "here",
    )
    .expect("a source");
    let spans = fn_spans(&src.code);
    let read = |name: &str| {
        let d = src.def(spans.iter().find(|f| f.2 == name).expect("defined"));
        (d.public, d.of_trait.clone(), d.owner.clone(), d.takes_text)
    };
    let here = |text| (true, None, "here".to_string(), text);
    assert_eq!(read("k"), (true, None, "Engine".to_string(), true));
    assert_eq!(read("from"), (false, Some("From".to_string()), "Thing".to_string(), true));
    assert_eq!(
        read("m"),
        (false, None, "here".to_string(), true),
        "a tuple's `&str`, not the function's"
    );
    assert_eq!(read("n"), here(false), "past the generics' parentheses");
    assert_eq!(read("o"), here(true), "a generic bound by text");
    assert_eq!(read("p"), here(true), "a `where` bound");
    assert_eq!(read("q"), here(true), "an `impl` parameter");
}
