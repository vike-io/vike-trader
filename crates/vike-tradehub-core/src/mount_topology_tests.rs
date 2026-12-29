//! The runtime-mount record's own suite, moved with it from vike-core (2026-12-28): its bytes, its order, what an
//! unreadable or old file does, and the core's hook over it ([`MountTopologyFile`]).

use super::*;

/// A fresh state directory for one test that does NOT exist yet (`upsert` creates it, and an absent one reads empty),
/// one level inside a temporary root that is removed when this drops, on a failing run too.
struct StateDir {
    _root: tempfile::TempDir,
    path: PathBuf,
}

impl std::ops::Deref for StateDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

fn unique_temp_dir(tag: &str) -> StateDir {
    let root = tempfile::Builder::new()
        .prefix(&format!("vike-tradehub-core-mount-topology-{tag}-"))
        .tempdir()
        .expect("a temp root");
    let path = root.path().join("state");
    StateDir { _root: root, path }
}

fn spec(cid: &str) -> MountSpec {
    MountSpec {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        account: None,
        controller_id: Some(cid.to_string()),
        file: None,
        name: Some("test_quoter".into()),
        rhai: None,
        params: vike_model::params::Params::new(),
        order_client_id_code: None,
    }
}

/// **The file's bytes, exactly** (a GOLDEN, pinned before the module left vike-core on 2026-12-28 and moved with
/// it): two mounts, then an unmount of the first, then of the second. Pretty JSON of the records' value, keys
/// sorted (no `serde_json/preserve_order` in the tree: `Cargo.lock`'s `serde_json` pulls no `indexmap`), no
/// trailing newline; an empty list is `[]`.
#[test]
fn the_record_file_holds_exactly_these_bytes() {
    const RT_A: &str = concat!(
        "  {\n    \"mounted_at_ms\": 1700000000000,\n    \"spec\": {\n",
        "      \"controller_id\": \"rt-a\",\n      \"interval\": \"1m\",\n",
        "      \"name\": \"test_quoter\",\n      \"params\": {},\n",
        "      \"symbol\": \"BTCUSDT\",\n      \"venue\": \"sim\"\n    }\n  }"
    );
    const RT_B: &str = concat!(
        "  {\n    \"mounted_at_ms\": 1700000000001,\n    \"spec\": {\n",
        "      \"controller_id\": \"rt-b\",\n      \"interval\": \"1m\",\n",
        "      \"name\": \"test_quoter\",\n      \"params\": {},\n",
        "      \"symbol\": \"BTCUSDT\",\n      \"venue\": \"sim\"\n    }\n  }"
    );
    let dir = unique_temp_dir("golden");
    let bytes = |dir: &Path| String::from_utf8(std::fs::read(topology_path(dir)).unwrap()).unwrap();
    upsert(&dir, MountRecord::stamped(spec("rt-a"), 1_700_000_000_000)).unwrap();
    upsert(&dir, MountRecord::stamped(spec("rt-b"), 1_700_000_000_001)).unwrap();
    assert_eq!(bytes(&dir), format!("[\n{RT_A},\n{RT_B}\n]"), "two mounts, in mount order");
    remove(&dir, "rt_a").unwrap();
    assert_eq!(bytes(&dir), format!("[\n{RT_B}\n]"), "the unmount rewrote the list without it");
    remove(&dir, "rt_b").unwrap();
    assert_eq!(bytes(&dir), "[]", "the last unmount leaves an empty list");
}

/// Upsert appends in mount order, replaces in place on a same-id re-mount, and `remove`
/// forgets exactly the named id.
#[test]
fn upsert_orders_replaces_and_remove_forgets() {
    let dir = unique_temp_dir("crud");
    assert!(read(&dir).is_empty(), "absent file reads empty, silently");

    upsert(&dir, MountRecord::stamped(spec("rt-a"), 1_700_000_000_000)).unwrap();
    upsert(&dir, MountRecord::stamped(spec("rt-b"), 1_700_000_000_000)).unwrap();
    let ids: Vec<String> = read(&dir).iter().map(MountRecord::mount_id).collect();
    assert_eq!(ids, vec!["rt_a", "rt_b"], "mount order is resurrect order, ids sanitized");

    // Same-id upsert replaces IN PLACE (position kept), never duplicates.
    let mut re = MountRecord::stamped(spec("rt-a"), 1_700_000_000_000);
    re.spec.params = [("n", 2_i64)].into_iter().collect();
    upsert(&dir, re).unwrap();
    let records = read(&dir);
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[0].spec.params,
        [("n", 2_i64)].into_iter().collect::<vike_model::params::Params>()
    );

    remove(&dir, "rt_a").unwrap();
    let ids: Vec<String> = read(&dir).iter().map(MountRecord::mount_id).collect();
    assert_eq!(ids, vec!["rt_b"]);
    // Removing an unrecorded id is a quiet no-op (spawn-time mounts are never recorded).
    remove(&dir, "never_recorded").unwrap();
    assert_eq!(read(&dir).len(), 1);
}

/// ⚠ **A mount naming the DEFAULT account used to be SILENTLY NOT RECORDED, so it was not
/// resurrected after a restart — and this is the gate for it.**
///
/// `vike_model::accounts::account_keys::AccountLabel`'s own `Serialize` refuses
/// [`vike_model::accounts::account_keys::AccountLabel::Default`], deliberately: that spelling is exactly
/// what `AccountLabel::parse` rejects. `crates/vike-tradehub/src/server/control/lowering.rs`'s
/// `CommandWire::MountStrategy` arm nevertheless admits it — it reads the field with
/// `parse_wire_account`, the same parser the ORDER plane uses, and its own comment argues why —
/// so `Some(Default)` genuinely reaches a [`MountSpec`] on a live node.
///
/// [`write_all`] then hit `serde_json::to_value(records).map_err(std::io::Error::other)?`. It
/// does not panic (the journal writer's twin `.expect`s and killed the fold thread instead), so
/// the failure was the quiet kind: `upsert` returned an `Err` the mount arm does not surface,
/// the mount RAN, and the topology sidecar the composition root replays at startup never got
/// the record. Nobody saw an error at the time; they saw a missing mount after a restart, with
/// nothing connecting the two.
///
/// ⚠ The cure is deliberately NOT a refusal at the mount edge: the order plane round-trips
/// `DEFAULT`, both planes parse it with the SAME `parse_wire_account`, and a node that admitted
/// four characters on one plane and rejected them on the other would be the disagreement this
/// whole seam exists to prevent. So [`MountSpec::account`] carries
/// `vike_model::accounts::account_keys::wire_account_option`, exactly as `vike_model::OrderRequest::
/// account` does.
///
/// This drives the REAL `upsert`/`read` pair rather than the serializer, and it reads the
/// account BACK: a representation that wrote something the reader cannot parse would satisfy an
/// `is_ok()` and then resurrect nothing, which is the same defect wearing a green.
#[test]
fn a_mount_naming_the_default_account_is_recorded_and_reads_back() {
    let dir = unique_temp_dir("default-account");
    let mut named = spec("rt-default");
    named.account = Some(vike_model::accounts::account_keys::AccountLabel::Default);

    upsert(&dir, MountRecord::stamped(named, 1_700_000_000_000))
        .expect("recording a DEFAULT-account mount must SUCCEED — an Err here is the defect");

    let records = read(&dir);
    assert_eq!(records.len(), 1, "the record must be on disk, not silently dropped");
    assert_eq!(
        records[0].spec.account,
        Some(vike_model::accounts::account_keys::AccountLabel::Default),
        "…and it must read back as the DEFAULT account: `Some(Default)` and `None` are \
         different mounts, so a sidecar that collapsed them would resurrect the wrong one"
    );

    // A LABELLED account is unchanged by the pair — the bytes and the round-trip are exactly
    // what they were, which is what makes this a representation fix rather than a format move.
    let mut labelled = spec("rt-alt");
    labelled.account = Some(
        vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("a legal label"),
    );
    upsert(&dir, MountRecord::stamped(labelled, 1_700_000_000_000)).unwrap();
    let records = read(&dir);
    assert_eq!(records.len(), 2);
    assert_eq!(
        records[1].spec.account,
        vike_model::accounts::account_keys::AccountLabel::parse("ALT").ok(),
        "the labelled account still round-trips"
    );

    // …and an ACCOUNT-LESS mount, which is every mount that existed before the field, still
    // records an ABSENT account rather than acquiring a DEFAULT one.
    upsert(&dir, MountRecord::stamped(spec("rt-bare"), 1_700_000_000_000)).unwrap();
    assert_eq!(
        read(&dir)[2].spec.account,
        None,
        "absence is still absence — it is a different mount from one that NAMES the default"
    );
}

/// Every entry of `dir` whose name starts with `prefix`.
fn entries_starting(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .collect()
}

/// **A file that exists and does not parse, or cannot be read, reads EMPTY (never an `Err`: a
/// boot must not fail on it), is set aside with what it held, and the next upsert and remove of
/// this run are REFUSED instead of writing a list that would erase the mounts it held.** A
/// directory stands in for an unreadable file (a lane may run as root, which reads a mode-000
/// file).
#[test]
fn an_unreadable_or_corrupt_file_is_set_aside_and_no_upsert_erases_it() {
    let corrupt = unique_temp_dir("corrupt");
    let folder = |dir: &Path| topology_path(dir).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(folder(&corrupt)).unwrap();
    std::fs::write(topology_path(&corrupt), b"{ not json [").unwrap();
    let unreadable = unique_temp_dir("unreadable");
    std::fs::create_dir_all(topology_path(&unreadable).join("held")).unwrap();

    for dir in [&corrupt, &unreadable] {
        assert!(read(dir).is_empty(), "reads empty, never panics or errors");
        let aside = entries_starting(&folder(dir), "runtime_mounts.json.unreadable-");
        assert_eq!(aside.len(), 1, "set aside beside itself: {aside:?}");

        let refused = upsert(dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000));
        assert!(refused.is_err(), "the upsert is refused, not written over what it could not read");
        assert!(remove(dir, "rt_a").is_err(), "and so is a remove");
        assert!(!topology_path(dir).exists(), "nothing was written in its place");
        assert!(read(dir).is_empty());
        assert_eq!(entries_starting(&folder(dir), "runtime_mounts.json.unreadable-"), aside);
    }
    assert_eq!(
        std::fs::read(
            entries_starting(&folder(&corrupt), "runtime_mounts.json.unreadable-")[0].as_path()
        )
        .unwrap(),
        b"{ not json [",
        "the set-aside file keeps what it held"
    );
    let aside = entries_starting(&folder(&unreadable), "runtime_mounts.json.unreadable-");
    assert!(aside[0].join("held").is_dir(), "a directory is set aside whole");
}

/// The record where a build before 2026-12-16 wrote it, directly in the state directory.
fn plant_old(dir: &Path, ids: &[&str]) -> PathBuf {
    let records: Vec<MountRecord> =
        ids.iter().map(|id| MountRecord::stamped(spec(id), 1_700_000_000_000)).collect();
    std::fs::create_dir_all(dir).unwrap();
    let old = dir.join(vike_paths::state_path::RUNTIME_MOUNTS_FILE);
    std::fs::write(&old, serde_json::to_vec(&records).unwrap()).unwrap();
    old
}

fn ids(dir: &Path) -> Vec<String> {
    read(dir).iter().map(MountRecord::mount_id).collect()
}

/// **The one-time move: only the old record exists** — the first read renames it into the mounts folder, with
/// every mount it held, and the next write keeps them.
#[test]
fn an_old_record_alone_moves_into_the_mounts_folder_whole() {
    let dir = unique_temp_dir("move-old");
    let old = plant_old(&dir, &["rt-a", "rt-b"]);
    let bytes = std::fs::read(&old).unwrap();

    assert_eq!(ids(&dir), vec!["rt_a", "rt_b"], "every mount the old record held");
    assert!(!old.exists(), "moved, not copied");
    assert_eq!(std::fs::read(topology_path(&dir)).unwrap(), bytes, "moved as it was");

    upsert(&dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000)).unwrap();
    assert_eq!(ids(&dir), vec!["rt_a", "rt_b", "rt_c"]);
    assert!(!old.exists(), "nothing is written in the old place");
}

/// **Both records exist**: the mounts folder's is read and written, and the old one is left byte for byte.
#[test]
fn with_both_records_the_folders_wins_and_the_old_one_is_untouched() {
    let dir = unique_temp_dir("move-both");
    upsert(&dir, MountRecord::stamped(spec("rt-new"), 1_700_000_000_000)).unwrap();
    let old = plant_old(&dir, &["rt-old"]);
    let bytes = std::fs::read(&old).unwrap();

    assert_eq!(ids(&dir), vec!["rt_new"], "the folder's record wins");
    upsert(&dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000)).unwrap();
    assert_eq!(ids(&dir), vec!["rt_new", "rt_c"]);
    assert_eq!(std::fs::read(&old).unwrap(), bytes, "the old record is left as it was");
}

/// **The old record is never lost when it cannot be moved** (a FILE stands where the mounts folder goes): it is
/// read where it is and stays there, and the next write puts its mounts and the new one in the folder's place —
/// here refused like the move, so the old file still holds every mount.
#[test]
fn an_old_record_that_cannot_be_moved_is_read_in_place_and_kept() {
    let dir = unique_temp_dir("move-blocked");
    let old = plant_old(&dir, &["rt-a", "rt-b"]);
    let bytes = std::fs::read(&old).unwrap();
    std::fs::write(dir.join(vike_paths::state_path::RUNTIME_MOUNTS_SUBDIR), b"not a folder")
        .unwrap();

    assert_eq!(ids(&dir), vec!["rt_a", "rt_b"], "read where it is");
    assert_eq!(std::fs::read(&old).unwrap(), bytes, "and kept, byte for byte");
    assert!(upsert(&dir, MountRecord::stamped(spec("rt-c"), 1_700_000_000_000)).is_err());
    assert_eq!(std::fs::read(&old).unwrap(), bytes, "a failed write leaves it too");
}

/// The record round-trips through serde with the spec verbatim, and `mounted_at_ms` is
/// `#[serde(default)]` so a hand-written or older record without it still reads.
#[test]
fn records_roundtrip_and_timestamp_is_defaulted() {
    let dir = unique_temp_dir("roundtrip");
    upsert(&dir, MountRecord::stamped(spec("rt-a"), 1_700_000_000_000)).unwrap();
    let records = read(&dir);
    assert_eq!(records[0].spec.name.as_deref(), Some("test_quoter"));
    assert!(records[0].mounted_at_ms > 0, "stamped with wall clock");

    // A record written without the timestamp field still reads (defaulted to 0).
    std::fs::write(
        topology_path(&dir),
        serde_json::to_vec(&serde_json::json!([{ "spec": spec("rt-b") }])).unwrap(),
    )
    .unwrap();
    let records = read(&dir);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].mount_id(), "rt_b");
    assert_eq!(records[0].mounted_at_ms, 0);
}

/// **A sidecar written while `MountSpec::params` was a `serde_json::Value` reads back, and
/// rewrites to the same bytes.** `OLD` is a record in the shape the old writer produced (every
/// params kind: integers, a whole-number float, strings, a mixed array, nested and empty
/// tables). It must read as a record whose integers stay `Int` and floats `Float`, and the
/// next whole-file rewrite must produce exactly what the old writer would have written for
/// it, so a daemon upgraded across the type change neither loses nor re-shapes a mount.
#[test]
fn a_sidecar_written_before_params_became_a_table_type_reads_back_byte_identically() {
    const OLD: &str = concat!(
        r#"[{"mounted_at_ms":1700000000000,"spec":{"controller_id":"rt-old","#,
        r#""interval":"1m","name":"grid","params":{"empty":{},"#,
        r#""levels":[1,2.5,"a",{"k":-3}],"nested":{"inner":{"flag":true,"x":0.25}},"#,
        r#""rungs":2,"side":"buy","size":2.0,"step":1.5},"#,
        r#""symbol":"BTCUSDT","venue":"sim"}}]"#
    );
    let dir = unique_temp_dir("old-shape");
    std::fs::create_dir_all(topology_path(&dir).parent().unwrap()).unwrap();
    std::fs::write(topology_path(&dir), OLD).unwrap();

    let records = read(&dir);
    assert_eq!(records.len(), 1, "the old-shape record must read, not be dropped as corrupt");
    assert_eq!(records[0].mount_id(), "rt_old");
    let params = &records[0].spec.params;
    use vike_model::params::ParamValue;
    assert_eq!(params.get("rungs"), Some(&ParamValue::Int(2)), "an integer stays an Int");
    assert_eq!(params.get("size"), Some(&ParamValue::Float(2.0)), "2.0 stays a Float");
    assert_eq!(params.get("side").and_then(ParamValue::as_str), Some("buy"));

    // The rewrite is the old writer's document: `write_all` pretty-prints the records' JSON
    // value, which for this file is `OLD`'s own. ⚠ Compared as a VALUE plus the two number
    // spellings, not as raw bytes: the KEY ORDER of a `serde_json::Value` follows
    // `serde_json`'s `preserve_order` feature, which a workspace-wide build can switch on
    // through another crate (struct order then, sorted order in a per-crate build; the
    // DataFusion crates did until 55.2.0, and nothing in `Cargo.lock` does now), so a
    // byte comparison against `OLD`'s own text passes in one build and fails in the other.
    // What an upgrade must not change is the DOCUMENT and how each number is spelled.
    write_all(&dir, &records).unwrap();
    let written = std::fs::read_to_string(topology_path(&dir)).unwrap();
    let old_value: serde_json::Value = serde_json::from_str(OLD).unwrap();
    let new_value: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(new_value, old_value, "the rewritten sidecar must be the old writer's document");
    assert!(written.contains("\"rungs\": 2,"), "an integer stays spelled as an integer");
    assert!(written.contains("\"size\": 2.0,"), "a whole-number float keeps its `.0`");
}

/// **The core's hook writes what [`upsert`] and [`remove`] write** ([`MountTopologyFile`], the
/// `vike_core::MountTopologyHook` the core's mount arm and unmount call, stamped with the time the core hands it):
/// the same bytes after a mount and after its unmount as the functions the golden above pins.
#[test]
fn the_hook_writes_the_record_the_functions_write() {
    let (by_hook, by_fn) = (unique_temp_dir("hook"), unique_temp_dir("hook-fn"));
    let hook: Box<dyn vike_core::MountTopologyHook> =
        Box::new(MountTopologyFile::in_state_dir(&by_hook));
    let bytes = |dir: &Path| std::fs::read(topology_path(dir)).unwrap();
    hook.upsert(&spec("rt-a"), 1_700_000_000_000).unwrap();
    upsert(&by_fn, MountRecord::stamped(spec("rt-a"), 1_700_000_000_000)).unwrap();
    assert_eq!(bytes(&by_hook), bytes(&by_fn), "a mount");
    assert_eq!(read(&by_hook)[0].mounted_at_ms, 1_700_000_000_000, "the core's time");
    hook.remove("rt_a").unwrap();
    remove(&by_fn, "rt_a").unwrap();
    assert_eq!(bytes(&by_hook), bytes(&by_fn), "its unmount");
}
