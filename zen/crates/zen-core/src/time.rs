//! Local time helpers with the semantics of Python's naive `datetime`.

use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};

/// Now in local time, whole seconds.
pub fn now_local() -> NaiveDateTime {
    let n = Local::now().naive_local();
    n.with_nanosecond_zero()
}

trait Trunc {
    fn with_nanosecond_zero(self) -> Self;
}

impl Trunc for NaiveDateTime {
    fn with_nanosecond_zero(self) -> Self {
        use chrono::Timelike;
        self.with_nanosecond(0).unwrap_or(self)
    }
}

/// Epoch seconds of a local naive time (the earlier one in a DST fold).
pub fn local_epoch(t: NaiveDateTime) -> f64 {
    let dt = Local
        .from_local_datetime(&t)
        .earliest()
        .or_else(|| Local.from_local_datetime(&t).latest());
    match dt {
        Some(d) => d.timestamp() as f64 + f64::from(d.timestamp_subsec_micros()) / 1e6,
        None => t.and_utc().timestamp() as f64,
    }
}

/// Local naive time of an epoch.
pub fn local_from_epoch(epoch: f64) -> NaiveDateTime {
    let secs = epoch.floor();
    let micros = ((epoch - secs) * 1e6).round() as u32;
    Local
        .timestamp_opt(secs as i64, micros.min(999_999) * 1000)
        .earliest()
        .map_or_else(
            || chrono::DateTime::UNIX_EPOCH.naive_utc(),
            |d| d.naive_local(),
        )
}

/// `datetime.fromisoformat(s)`: a date, optionally a time and a UTC offset.
/// Returns the naive wall time and the offset in seconds, when given.
pub fn parse_iso(s: &str) -> Option<(NaiveDateTime, Option<i32>)> {
    let s = s.trim();
    let (date_part, rest) = match s.find(['T', ' ']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let date = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()?;
    let Some(rest) = rest else {
        return Some((date.and_time(NaiveTime::MIN), None));
    };
    let (clock, offset) = split_offset(rest)?;
    let time = parse_clock(clock)?;
    Some((date.and_time(time), offset))
}

fn split_offset(s: &str) -> Option<(&str, Option<i32>)> {
    if let Some(c) = s.strip_suffix(['Z', 'z']) {
        return Some((c, Some(0)));
    }
    let Some(i) = s.rfind(['+', '-']) else {
        return Some((s, None));
    };
    let sign = if s.as_bytes()[i] == b'-' { -1 } else { 1 };
    let mut parts = s[i + 1..].split(':');
    let h: i32 = parts.next()?.parse().ok()?;
    let m: i32 = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    let sec: i32 = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    Some((&s[..i], Some(sign * (h * 3600 + m * 60 + sec))))
}

/// `HH[:MM[:SS[.ffffff]]]`.
pub fn parse_clock(s: &str) -> Option<NaiveTime> {
    let mut parts = s.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    let (sec, micro) = match parts.next() {
        None => (0, 0),
        Some(p) => match p.split_once('.') {
            None => (p.parse().ok()?, 0),
            Some((a, f)) => {
                let digits: String = f.chars().take(6).collect();
                if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let scaled = format!("{digits:0<6}");
                (a.parse().ok()?, scaled.parse().ok()?)
            }
        },
    };
    if parts.next().is_some() || s.is_empty() {
        return None;
    }
    NaiveTime::from_hms_micro_opt(h, m, sec, micro)
}

/// `datetime.fromisoformat(s).timestamp()`: naive times are local.
pub fn iso_epoch(s: &str) -> Option<f64> {
    let (t, offset) = parse_iso(s)?;
    Some(match offset {
        Some(off) => {
            t.and_utc().timestamp() as f64 - f64::from(off)
                + f64::from(chrono::Timelike::nanosecond(&t)) / 1e9
        }
        None => local_epoch(t),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_forms() {
        assert_eq!(iso_epoch("2026-12-18T10:00:00Z"), Some(1_797_588_000.0));
        assert_eq!(
            iso_epoch("2026-12-18T10:00:00.500+00:00"),
            Some(1_797_588_000.5)
        );
        assert_eq!(
            iso_epoch("2026-12-18T07:00:00-03:00"),
            Some(1_797_588_000.0)
        );
        assert!(iso_epoch("nope").is_none());
        assert!(parse_clock("25:00").is_none());
        assert!(parse_clock("09:30").is_some());
    }
}
