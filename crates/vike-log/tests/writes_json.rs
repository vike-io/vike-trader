//! `init` with a temp dir must produce a rolling JSON file containing an emitted event, which
//! `vike_log::log_files` finds and cuts by its stamp.
use std::fs;
use std::io::BufReader;
use std::time::{Duration, SystemTime};

#[test]
fn init_writes_json_line_to_dir() {
    // ⚠ A bound `TempDir`, not a pid-keyed path: it is removed on every exit path, panics included.
    let tmp = tempfile::tempdir().expect("temp log dir");
    let dir = tmp.path().to_path_buf();
    let config = vike_log::LogConfig {
        file_prefix: "test".to_string(),
        dir: Some(dir.clone()),
        ..Default::default()
    };
    let guards = vike_log::init(config);
    tracing::info!(marker = "hello_json", "integration event");
    drop(guards); // flush the non-blocking writer

    // find the rolling file (daily suffix) and assert our marker landed as JSON
    let mut found = false;
    for entry in fs::read_dir(&dir).expect("log dir exists") {
        let contents = fs::read_to_string(entry.unwrap().path()).unwrap_or_default();
        if contents.contains("hello_json") && contents.trim_start().starts_with('{') {
            found = true;
        }
    }
    assert!(found, "expected a JSON log line containing the marker in {dir:?}");

    // The reading side knows the file layer's names and stamps: a window around now finds the file
    // and keeps the line, one in the past keeps nothing (`vike_log::log_files`).
    let now = SystemTime::now();
    let hour = Duration::from_secs(3_600);
    let files = vike_log::log_files::in_window(&dir, Some(&["test"][..]), now - hour, now + hour)
        .expect("list the log dir");
    assert_eq!(files.len(), 1, "{files:?}");
    let cut = |since, until| {
        let log = BufReader::new(fs::File::open(&files[0].path).expect("open the log"));
        let mut out = Vec::new();
        vike_log::log_files::slice(
            log,
            since,
            until,
            u64::MAX,
            vike_log::log_files::line_time,
            &mut out,
        )
        .expect("slice");
        String::from_utf8(out).expect("utf-8")
    };
    assert!(cut(now - hour, now + hour).contains("hello_json"));
    assert_eq!(cut(now - hour * 2, now - hour), "");
}
