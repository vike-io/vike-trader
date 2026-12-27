use super::*;

/// Both outcomes are recorded under the caller's actor: a row the writer refuses (here: no database yet) is a
/// `Refused` record of the attempt carrying the writer's reason, and the refusal comes back; a row it writes is an
/// `AppliedPendingRestart` record of the cells the writer returned. The desktop's Server group records its dial rows
/// by this, the refusal included.
#[test]
fn a_written_and_a_refused_row_are_both_recorded_under_the_callers_actor() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let budget = Duration::from_millis(3_000);
    let (key, value) = ("config.node_addr", "127.0.0.1:17879");
    let mut seen = Vec::new();
    let refused =
        write_setting_journalled(dir.path(), key, value, budget, ChangeActor::Gui, |o, c| {
            seen.push((o, c.clone()));
        })
        .expect_err("there is no database to write");
    let attempt =
        Change::set_setting(ChangeOutcome::Refused, ChangeActor::Gui, "config", key, None, value)
            .with_reason(Some(&refused.to_string()));
    assert_eq!(seen, vec![(ChangeOutcome::Refused, attempt)]);

    vike_secrets::create_store(dir.path().to_str()).expect("an empty store");
    seen.clear();
    let report =
        write_setting_journalled(dir.path(), key, value, budget, ChangeActor::Gui, |o, c| {
            seen.push((o, c.clone()));
        })
        .expect("the row is written");
    let written = Change::set_setting(
        ChangeOutcome::AppliedPendingRestart,
        ChangeActor::Gui,
        "config",
        &report.key,
        None,
        &report.new_value,
    );
    assert_eq!(seen, vec![(ChangeOutcome::AppliedPendingRestart, written)]);
}

/// A removal is recorded under the caller's actor as `<set>` to `<unset>`, the value never repeated; a key with no row
/// is no removal and no record, and neither is a box with no database.
#[test]
fn a_removed_row_is_recorded_without_its_value_and_a_missing_row_is_nothing() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let budget = Duration::from_millis(3_000);
    let key = "config.hub_proxy";
    let mut seen = Vec::new();
    let no_database =
        unset_setting_journalled(dir.path(), key, budget, ChangeActor::Gui, |o, c| {
            seen.push((o, c.clone()));
        });
    assert_eq!(no_database.map(|r| r.is_some()).ok(), Some(false), "no database, no row to remove");
    assert!(seen.is_empty(), "and no record: {seen:?}");

    vike_secrets::create_store(dir.path().to_str()).expect("an empty store");
    let none = unset_setting_journalled(dir.path(), key, budget, ChangeActor::Gui, |o, c| {
        seen.push((o, c.clone()));
    });
    assert_eq!(none.map(|r| r.is_some()).ok(), Some(false), "no row, no removal");
    assert!(seen.is_empty(), "and no record: {seen:?}");

    write_setting_journalled(
        dir.path(),
        key,
        "127.0.0.1:17877",
        budget,
        ChangeActor::Gui,
        |_, _| {},
    )
    .expect("the row is written");
    let removed = unset_setting_journalled(dir.path(), key, budget, ChangeActor::Gui, |o, c| {
        seen.push((o, c.clone()));
    })
    .expect("the row is removed")
    .expect("it had one");
    assert_eq!(removed.key, key);
    let record = Change::set_setting(
        ChangeOutcome::AppliedPendingRestart,
        ChangeActor::Gui,
        "config",
        key,
        Some(vike_config::redact::SET),
        vike_config::redact::UNSET,
    )
    .with_reason(Some("the row was removed; its value is not recorded"));
    assert_eq!(seen, vec![(ChangeOutcome::AppliedPendingRestart, record)]);
}
