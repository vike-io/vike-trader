//! **The render specs a typed param needs that Rust's format specs do not have**: `upper` (a venue's or an enum
//! value's word in capitals, as a template that wrote `{:?}` of an uppercase variant showed it), `time` (unix
//! milliseconds as an RFC 3339 UTC instant) and `duration` (nanoseconds as `std::time::Duration`'s `Debug`). The one
//! writer of each, behind `render_template`'s `write_value`, so every screen writes the same bytes.

use core::fmt::Write as _;

use crate::{EnumCode, ParamValue, VENUE_VOCABULARY, word_of};

/// The specs this module writes.
pub(crate) const SPECS: [&str; 3] = ["upper", "time", "duration"];

/// `value` under `spec` (one of [`SPECS`]), or `None` for a pair it does not write.
pub(crate) fn write(out: &mut String, value: &ParamValue, spec: &str) -> Option<()> {
    match (spec, value) {
        ("upper", ParamValue::Venue(code)) => {
            out.push_str(&word_of(VENUE_VOCABULARY, u16::from(*code))?.to_uppercase());
        }
        ("upper", ParamValue::Enum(EnumCode(ty, code))) => {
            out.push_str(&word_of(*ty, *code)?.to_uppercase())
        }
        ("time", ParamValue::Int(millis)) => write_instant(out, *millis),
        ("time", ParamValue::Uint(millis)) => write_instant(out, i64::try_from(*millis).ok()?),
        ("duration", ParamValue::Uint(nanos)) => {
            write!(out, "{:?}", std::time::Duration::from_nanos(*nanos)).ok()?;
        }
        _ => return None,
    }
    Some(())
}

/// `millis` since the unix epoch as `YYYY-MM-DDTHH:MM:SS[.mmm]Z`, the millis written only when not zero.
fn write_instant(out: &mut String, millis: i64) {
    let seconds = millis.div_euclid(1000);
    let milli = millis.rem_euclid(1000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let of_day = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (of_day / 3600, of_day % 3600 / 60, of_day % 60);
    let _ = write!(out, "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    if milli != 0 {
        let _ = write!(out, ".{milli:03}");
    }
    out.push('Z');
}

/// The proleptic Gregorian (year, month, day) of `days` since 1970-01-01 (Howard Hinnant's `civil_from_days`).
/// shortcut: a copy of `vike_utility::calendar`'s, since the kit links no crate; its test pins the same dates.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::write;
    use crate::ParamValue;

    fn written(value: ParamValue, spec: &str) -> Option<String> {
        let mut out = String::new();
        write(&mut out, &value, spec).map(|()| out)
    }

    #[test]
    fn time_writes_an_rfc3339_utc_instant() {
        assert_eq!(written(ParamValue::Int(0), "time").as_deref(), Some("1970-01-01T00:00:00Z"));
        assert_eq!(
            written(ParamValue::Uint(1_700_000_000_123), "time").as_deref(),
            Some("2023-11-14T22:13:20.123Z")
        );
        assert_eq!(
            written(ParamValue::Int(-1), "time").as_deref(),
            Some("1969-12-31T23:59:59.999Z")
        );
        assert_eq!(
            written(ParamValue::Int(951_782_400_000), "time").as_deref(),
            Some("2000-02-29T00:00:00Z")
        );
        assert_eq!(written(ParamValue::Float(1.0), "time"), None);
    }

    #[test]
    fn duration_writes_std_debug() {
        assert_eq!(written(ParamValue::Uint(1_500_000_000), "duration").as_deref(), Some("1.5s"));
        assert_eq!(written(ParamValue::Int(5), "duration"), None);
    }

    #[test]
    fn upper_needs_a_taught_vocabulary() {
        crate::PRODUCERS.teach();
        let code = crate::AsParam::as_param(&crate::Producer::StrategyBuilder);
        assert_eq!(written(code, "upper").as_deref(), Some("STRATEGY BUILDER"));
        assert_eq!(written(ParamValue::Uint(1), "upper"), None);
    }
}
