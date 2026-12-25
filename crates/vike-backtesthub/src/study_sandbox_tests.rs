//! The study sandbox's channel, its two halves' caps and its folder read, in-process (the child itself is the
//! lane's: `crates/vike-strategy-sandbox/tests/study_child.rs`).

use std::time::Duration;

use vike_data::{HistoryStoreMemory, TimestampRange};
use vike_user_research::{StudyForwardRun, StudyRuns};

use super::*;

#[test]
fn a_message_crosses_whole_in_one_frame_or_many() {
    for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK + 3] {
        let message: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let id = 7 + len as u64;
        let mut wire = Vec::new();
        write_message(&mut wire, CALL, id, &message).unwrap();
        write_message(&mut wire, DONE, 0, b"end").unwrap();
        let mut input = wire.as_slice();
        assert_eq!(
            read_message(&mut input, MAX_MESSAGE).unwrap(),
            (CALL, id, message),
            "{len} bytes"
        );
        assert_eq!(read_message(&mut input, MAX_MESSAGE).unwrap(), (DONE, 0, b"end".to_vec()));
        let end = read_message(&mut input, MAX_MESSAGE).unwrap_err();
        assert_eq!(end.kind(), io::ErrorKind::UnexpectedEof);
    }
}

#[test]
fn a_frame_over_the_cap_is_refused_before_it_is_read() {
    let mut wire = Vec::new();
    write_frame(&mut wire, CALL, 1, true, &[]).unwrap();
    wire[..4].copy_from_slice(&u32::try_from(CHUNK + 1).unwrap().to_be_bytes());
    let err = read_message(&mut wire.as_slice(), MAX_MESSAGE).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

/// A message past the reader's cap is said as soon as the frame that crosses it arrives, before that frame is
/// read; one exactly at the cap is whole.
#[test]
fn a_message_over_the_readers_cap_is_refused_before_its_frame_is_read() {
    let mut wire = Vec::new();
    write_message(&mut wire, CALL, 1, &[7; 100]).unwrap();
    assert_eq!(read_message(&mut wire.as_slice(), 100).unwrap().2.len(), 100);
    let err = read_message(&mut wire.as_slice(), 99).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::FileTooLarge);
}

/// A study folder is its `.rs` files, sorted, its entry among them; its name is checked before any
/// read (it arrives on the wire), and a folder without its entry file is no study.
#[test]
fn a_study_folder_is_read_as_its_sorted_rust_files() {
    let root = tempfile::tempdir().expect("studies folder");
    let study = root.path().join("poly_mm");
    std::fs::create_dir_all(&study).unwrap();
    for (file, text) in
        [("poly_mm.rs", "mod matrix;"), ("matrix.rs", "// m"), ("baseline.toml", "x = 1")]
    {
        std::fs::write(study.join(file), text).unwrap();
    }
    let (name, files) = read_study(&study).expect("a study");
    assert_eq!(name, "poly_mm");
    let names: Vec<&str> = files.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(names, ["matrix.rs", "poly_mm.rs"], "the recipe is no source");

    let words = |dir: &Path| match read_study(dir) {
        Err(StudyError::Study(why)) => why,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(words(&root.path().join("..")).contains("[a-z][a-z0-9_]*"));
    assert!(words(&root.path().join("Bad-Name")).contains("[a-z][a-z0-9_]*"));
    assert!(words(&root.path().join("absent")).contains("copy `absent.rs`"));
    std::fs::remove_file(study.join("poly_mm.rs")).unwrap();
    assert!(words(&study).contains("holds no `poly_mm.rs`"));
}

// ---- the two halves' caps, over OS pipes ----------------------------------------------------------

/// Saved runs whose forecasts take `HOLD` to read: a request the parent answers slowly, so the requests a study
/// sends back to back are all in flight at once.
struct SlowRuns;

const HOLD: Duration = Duration::from_millis(300);

impl StudyRuns for SlowRuns {
    fn forecasts(&self, _: &str) -> Result<Vec<vike_model::ForecastRow>, String> {
        thread::sleep(HOLD);
        Ok(Vec::new())
    }

    fn trades(&self, _: &str) -> Result<Vec<vike_model::Trade>, String> {
        Ok(Vec::new())
    }

    fn forward(&self, run_id: &str) -> Result<StudyForwardRun, String> {
        Err(format!("no forward run {run_id}"))
    }
}

/// The request a study's context sends for a saved run's forecasts (`StudyContext::runs`), spelled here as the
/// one shared wire spells it (`vike_user_research::file`'s msgpack with field names): what a study that writes
/// the channel itself sends, bypassing its context.
fn forecasts_request() -> Vec<u8> {
    #[derive(serde::Serialize)]
    enum Call {
        RunForecasts { run_id: String },
    }
    rmp_serde::to_vec_named(&Call::RunForecasts { run_id: "r".to_string() }).expect("encoded")
}

fn slow_context() -> StudyContext {
    StudyContext::new(
        Arc::new(HistoryStoreMemory::new()),
        TimestampRange::of(0, 1),
        "unused".into(),
    )
    .with_runs(Arc::new(SlowRuns))
}

/// The parent's half over pipes, its far end played by `child` (handed the stream down and the stream up);
/// what the relay answered, and what `child` returned.
fn relayed_against<T: Send>(
    slots: usize,
    max_message: usize,
    child: impl FnOnce(io::PipeReader, io::PipeWriter) -> T + Send,
) -> (Result<Vec<u8>, String>, T) {
    let (down_read, down_write) = io::pipe().expect("a pipe down");
    let (mut up_read, up_write) = io::pipe().expect("a pipe up");
    let ctx = slow_context();
    let open = Open { slots, script: None };
    thread::scope(|scope| {
        let child = scope.spawn(move || child(down_read, up_write));
        let to_child = Box::new(down_write);
        let relayed =
            relay_study(to_child, &mut up_read, &open, b"start", &ctx, max_message, &|| {});
        // Closed as a killed child's pipe would be: a stand-in still writing up is told, never left blocked.
        drop(up_read);
        (relayed, child.join().expect("the stand-in child"))
    })
}

/// **A study past its slots is refused, typed, and its run stopped**: a child that sends three requests at
/// once where its run has two slots (its own side would have held the third) gets `TooManyCalls`, and the
/// relay still returns once the two in flight are answered.
#[test]
fn a_study_past_its_slots_is_refused_and_stopped() {
    let (relayed, opened) = relayed_against(2, MAX_STUDY_MESSAGE, |mut down, mut up| {
        let open = read_message(&mut down, MAX_MESSAGE).expect("the open");
        let start = read_message(&mut down, MAX_MESSAGE).expect("the start");
        for id in 0..3 {
            write_message(&mut up, CALL, id, &forecasts_request()).expect("a request up");
        }
        // Drained to the end, so no answer the parent writes blocks on a full pipe.
        while read_message(&mut down, MAX_MESSAGE).is_ok() {}
        (open.0, rmp_serde::from_slice::<Open>(&open.2).expect("an open").slots, start.0)
    });
    assert_eq!(opened, (OPEN, 2, START), "the run's slots go down first, then the start");
    assert_eq!(relayed, Err(RefusalStudyChannel::TooManyCalls { slots: 2 }.rendered()));
}

/// Within its slots the same study is answered, and its finished answer is the relay's.
#[test]
fn a_study_within_its_slots_is_answered() {
    let (relayed, answers) = relayed_against(2, MAX_STUDY_MESSAGE, |mut down, mut up| {
        let _ = (read_message(&mut down, MAX_MESSAGE), read_message(&mut down, MAX_MESSAGE));
        for id in 0..2 {
            write_message(&mut up, CALL, id, &forecasts_request()).expect("a request up");
        }
        let answers: Vec<u8> =
            (0..2).map(|_| read_message(&mut down, MAX_MESSAGE).expect("an answer").0).collect();
        write_message(&mut up, DONE, 0, b"finished").expect("the finished answer");
        answers
    });
    assert_eq!(answers, [ANSWER, ANSWER]);
    assert_eq!(relayed, Ok(b"finished".to_vec()));
}

/// **One message past the cap stops the run, typed**, before the parent holds more of it.
#[test]
fn a_study_message_over_the_cap_is_refused_and_stopped() {
    let (relayed, ()) = relayed_against(2, 1 << 20, |mut down, mut up| {
        let _ = (read_message(&mut down, MAX_MESSAGE), read_message(&mut down, MAX_MESSAGE));
        let _ = write_message(&mut up, CALL, 0, &vec![0; (1 << 20) + 1]);
    });
    assert_eq!(relayed, Err(RefusalStudyChannel::MessageTooLarge { cap_mib: 1 }.rendered()));
}

/// **The child's side holds a study's own requests to its slots**: a study asking from six threads at once has
/// at most its two slots in flight, the others waiting in the child, and every one is answered.
#[test]
fn the_childs_side_holds_a_studys_requests_to_its_slots() {
    let (down_read, mut down_write) = io::pipe().expect("a pipe down");
    let (mut up_read, up_write) = io::pipe().expect("a pipe up");
    let run: StudyFileRun = Box::new(|_start: &[u8], host: &(dyn Fn(&[u8]) -> Vec<u8> + Sync)| {
        thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| host(&b"ask"[..]));
            }
        });
        b"finished".to_vec()
    });
    let serve: host::Serve = Arc::new(|_: &[u8]| Vec::new());
    let open = rmp_serde::to_vec_named(&Open { slots: 2, script: None }).expect("an open");
    write_message(&mut down_write, OPEN, 0, &open).expect("the open");
    write_message(&mut down_write, START, 0, b"start").expect("the start");
    let down = Arc::new(Mutex::new(down_write));
    let (most, finished) = thread::scope(|scope| {
        let child = scope.spawn(move || {
            serve_child(Box::new(down_read), Box::new(up_write), Ok(Some((run, serve))))
        });
        let in_flight = Arc::new(AtomicUsize::new(0));
        let mut most = 0;
        let finished = loop {
            match read_message(&mut up_read, MAX_MESSAGE).expect("a frame up") {
                (CALL, id, _) => {
                    most = most.max(in_flight.fetch_add(1, Ordering::SeqCst) + 1);
                    let (down, in_flight) = (Arc::clone(&down), Arc::clone(&in_flight));
                    scope.spawn(move || {
                        thread::sleep(Duration::from_millis(50));
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        write_message(&mut *lock(&down), ANSWER, id, b"answer").expect("answered");
                    });
                }
                (DONE, _, finished) => break finished,
                (kind, _, _) => panic!("a frame of kind {kind}"),
            }
        };
        assert_eq!(child.join().expect("the child half"), ExitCode::SUCCESS);
        (most, finished)
    });
    assert_eq!(most, 2, "never more than the run's slots in flight, and both used");
    assert_eq!(finished, b"finished");
}
