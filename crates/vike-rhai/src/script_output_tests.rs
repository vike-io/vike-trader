use super::*;

/// Nothing written is no file; a line is kept as written, newline included.
#[test]
fn an_empty_output_is_no_file_and_a_line_is_kept_whole() {
    let output = ScriptOutput::default();
    assert_eq!(output.file_bytes(), None);
    output.line("hello");
    output.push(b"raw");
    assert_eq!(output.file_bytes().as_deref(), Some(&b"hello\nraw"[..]));
}

/// A child's output keeps nothing: what it is handed went to stderr, for its parent's buffer.
#[test]
fn an_output_to_stderr_keeps_nothing() {
    let output = ScriptOutput::to_stderr();
    output.line("to the parent");
    assert_eq!(output.file_bytes(), None);
}

/// **The cap holds for the whole FILE and the cut is said**: an output past [`SCRIPT_OUTPUT_CAP`] keeps its first
/// bytes, ends with the one line that counts every byte not kept, is no longer than the cap with that line in it, and
/// stays text (the character the cut falls inside goes whole), so a reader bounded by the same megabyte reads it.
#[test]
fn past_the_cap_the_first_bytes_are_kept_and_a_marker_counts_the_rest() {
    let output = ScriptOutput::default();
    // 13-byte lines after 8 bytes: the cut falls on the second byte of a line's second letter.
    let line = "цена 1.5\n";
    let lines = SCRIPT_OUTPUT_CAP / line.len() + 10;
    let written = format!("01234567{}", line.repeat(lines));
    output.push(written.as_bytes());
    let file = output.file_bytes().expect("a file");
    assert!(file.len() <= SCRIPT_OUTPUT_CAP, "{} bytes", file.len());
    let text = String::from_utf8(file).expect("a cut output is still text");
    let (kept, marker) = text.trim_end().rsplit_once('\n').expect("the marker is its own line");
    assert_eq!(kept.len(), SCRIPT_OUTPUT_CAP - CUT_LINE_ROOM - 1, "the half letter went too");
    assert!(written.starts_with(kept), "the first bytes, as written");
    let not_kept = written.len() - kept.len();
    assert_eq!(
        marker,
        format!(
            "[script output cut: {not_kept} more bytes past the {SCRIPT_OUTPUT_CAP}-byte cap were not kept]"
        )
    );
}

/// The output is this thread's only inside [`ScriptOutput::capture`], and the one before it comes back, a panic
/// included.
#[test]
fn a_capture_is_this_threads_until_it_ends() {
    assert!(ScriptOutput::current().is_none());
    let (outer, inner) = (ScriptOutput::default(), ScriptOutput::default());
    outer.capture(|| {
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            inner.capture(|| {
                ScriptOutput::current().expect("inner").line("in");
                panic!("unwinds");
            })
        }));
        assert!(unwound.is_err());
        ScriptOutput::current().expect("outer again").line("out");
        let other = std::thread::spawn(ScriptOutput::current).join().expect("joins");
        assert!(other.is_none(), "another thread holds none of it");
    });
    assert!(ScriptOutput::current().is_none());
    assert_eq!(inner.file_bytes().as_deref(), Some(&b"in\n"[..]));
    assert_eq!(outer.file_bytes().as_deref(), Some(&b"out\n"[..]));
}
