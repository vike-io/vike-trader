//! The two views of a report: the `--json` document and the human table.

use super::{Level, Report};

// ---------------------------------------------------------------------------------------------
// Printers
// ---------------------------------------------------------------------------------------------

/// The machine view — one object, so a monitor does not have to parse the table.
pub(super) fn report_json(report: &Report, strict: bool) -> serde_json::Value {
    serde_json::json!({
        "settings_dir": report.settings_dir.as_ref().map(|p| p.display().to_string()),
        "settings_dir_origin": report.origin.as_str(),
        "strict": strict,
        // The verdict, pre-computed: a reader must not have to re-implement the `--strict`
        // promotion rule to learn what the exit code was.
        "ok": !report.failed(strict),
        "failures": report.count(Level::Fail),
        "warnings": report.count(Level::Warn),
        "findings": report.findings.iter().map(|f| serde_json::json!({
            "subject": f.subject,
            "level": f.level.as_str(),
            "detail": f.detail,
        })).collect::<Vec<_>>(),
    })
}

/// The human view: the header, one line per finding, then the verdict.
pub(super) fn print_human(report: &Report, strict: bool) {
    match &report.settings_dir {
        Some(d) => println!("settings directory: {} ({})", d.display(), report.origin.phrase()),
        None => println!("settings directory: NONE ({})", report.origin.phrase()),
    }
    println!();

    let width = report.findings.iter().map(|f| f.subject.len()).max().unwrap_or(0);
    for f in &report.findings {
        let mut lines = f.detail.lines();
        println!("{}  {:<width$}  {}", f.level.tag(), f.subject, lines.next().unwrap_or_default());
        // A multi-line detail (the removed-variable refusal is a whole block) is indented under
        // the column rather than truncated: the paste-ready TOML line it carries is the entire
        // point of that message. The 8 is the header's own lead — a 4-char level tag plus the two
        // two-space gutters — so a continuation lands exactly under the first line's detail.
        for line in lines {
            println!("{:width$}        {line}", "");
        }
    }

    println!();
    let (fails, warns) = (report.count(Level::Fail), report.count(Level::Warn));
    println!("{fails} error(s), {warns} warning(s).");
    if fails > 0 {
        println!(
            "Something this box is configured for is not in force. Fix the FAIL lines above — a \
             daemon started in this state degrades silently."
        );
    } else if warns > 0 && !strict {
        println!(
            "Nothing is broken. The warnings are states an operator may legitimately have chosen \
             (`--strict` counts them as errors)."
        );
    } else if warns > 0 {
        println!("--strict: the warnings above are counted as errors.");
    }
}
