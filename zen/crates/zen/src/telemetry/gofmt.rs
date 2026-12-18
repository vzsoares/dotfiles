//! Go formatting the Go zen-telemetry's output depends on: time layouts,
//! durations, `path.Base`, `path.Match` and `encoding/json`'s indented,
//! HTML-escaped encoder.

use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use serde_json::Value;

/// An i64 as f64 without a cast; exact below 2^53.
pub fn to_f64(n: i64) -> f64 {
    let u = n.unsigned_abs();
    let hi = u32::try_from(u >> 32).unwrap_or(u32::MAX);
    let lo = u32::try_from(u & 0xffff_ffff).unwrap_or(0);
    let v = f64::from(hi) * 4_294_967_296.0 + f64::from(lo);
    if n < 0 { -v } else { v }
}

/// `tsLayout`: UTC, milliseconds truncated, `Z`.
pub fn ts<Tz: TimeZone>(t: &DateTime<Tz>) -> String {
    t.with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// `time.RFC3339` of the UTC time: whole seconds, `Z`.
pub fn rfc3339<Tz: TimeZone>(t: &DateTime<Tz>) -> String {
    t.with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Parses `tsLayout` back.
pub fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.3fZ")
        .ok()
        .filter(|_| s.len() == 24)
        .map(|n| n.and_utc())
}

/// `fmtDur`.
pub fn fmt_dur(ms: i64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        let secs = to_f64(ms / 1000) + to_f64((ms % 1000) * 1_000_000) / 1e9;
        format!("{secs:.1}s")
    } else if ms < 3_600_000 {
        format!("{}m{:02}s", ms / 60_000, (ms / 1000) % 60)
    } else {
        format!("{}h{:02}m", ms / 3_600_000, (ms / 60_000) % 60)
    }
}

/// `fmtBytes`.
pub fn fmt_bytes(b: i64) -> String {
    if b < 1024 {
        format!("{b}B")
    } else if b < 1 << 20 {
        format!("{:.1}K", to_f64(b) / 1024.0)
    } else {
        format!("{:.1}M", to_f64(b) / 1_048_576.0)
    }
}

/// `time.Duration.String` of a millisecond count.
pub fn go_duration(ms: i64) -> String {
    if ms == 0 {
        return "0s".into();
    }
    let neg = ms < 0;
    let ms = ms.unsigned_abs();
    let sign = if neg { "-" } else { "" };
    if ms < 1000 {
        return format!("{sign}{ms}ms");
    }
    let (h, m) = (ms / 3_600_000, (ms / 60_000) % 60);
    let s = (ms / 1000) % 60;
    let frac = ms % 1000;
    let secs = if frac == 0 {
        format!("{s}s")
    } else {
        format!("{s}.{}s", format!("{frac:03}").trim_end_matches('0'))
    };
    match (h, m) {
        (0, 0) => format!("{sign}{secs}"),
        (0, m) => format!("{sign}{m}m{secs}"),
        (h, m) => format!("{sign}{h}h{m}m{secs}"),
    }
}

/// `time.ParseDuration`, as whole milliseconds (truncated toward zero, like
/// `Duration.Milliseconds`). The fraction is scaled with integers, where Go
/// uses a float; they differ only past 15 significant digits.
pub fn parse_duration_ms(orig: &str) -> Option<i64> {
    const UNITS: &[(&str, u128)] = &[
        ("ns", 1),
        ("us", 1_000),
        ("µs", 1_000),
        ("μs", 1_000),
        ("ms", 1_000_000),
        ("s", 1_000_000_000),
        ("m", 60_000_000_000),
        ("h", 3_600_000_000_000),
    ];
    let mut s = orig;
    let mut neg = false;
    if let Some(c) = s.chars().next()
        && (c == '-' || c == '+')
    {
        neg = c == '-';
        s = &s[1..];
    }
    if s == "0" {
        return Some(0);
    }
    if s.is_empty() {
        return None;
    }
    let max = 1u128 << 63;
    let mut total: u128 = 0;
    while !s.is_empty() {
        let b = s.as_bytes();
        if !(b[0] == b'.' || b[0].is_ascii_digit()) {
            return None;
        }
        let int_len = b.iter().take_while(|c| c.is_ascii_digit()).count();
        let v: u128 = if int_len == 0 {
            0
        } else {
            s[..int_len].parse().ok().filter(|&v| v < max)?
        };
        s = &s[int_len..];
        let (mut frac, mut scale, mut frac_len) = (0u128, 1u128, 0);
        if s.starts_with('.') {
            s = &s[1..];
            frac_len = s.bytes().take_while(u8::is_ascii_digit).count();
            for d in s[..frac_len].bytes() {
                if scale < 1_000_000_000_000_000_000 {
                    frac = frac * 10 + u128::from(d - b'0');
                    scale *= 10;
                }
            }
            s = &s[frac_len..];
        }
        if int_len == 0 && frac_len == 0 {
            return None;
        }
        let unit_len = s
            .bytes()
            .take_while(|c| *c != b'.' && !c.is_ascii_digit())
            .count();
        if unit_len == 0 {
            return None;
        }
        let unit = UNITS.iter().find(|(u, _)| *u == &s[..unit_len])?.1;
        s = &s[unit_len..];
        let mut part = v.checked_mul(unit).filter(|&p| p <= max)?;
        part += frac * unit / scale;
        total += part;
        if total > max {
            return None;
        }
    }
    if !neg && total > max - 1 {
        return None;
    }
    let ms = i64::try_from(total / 1_000_000).ok()?;
    Some(if neg { -ms } else { ms })
}

/// `strconv.Quote` for the text Go error messages quote.
pub fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            c if c < ' ' || c == '\u{7f}' => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `path.Base`.
pub fn base(p: &str) -> &str {
    if p.is_empty() {
        return ".";
    }
    let t = p.trim_end_matches('/');
    if t.is_empty() {
        return "/";
    }
    match t.rfind('/') {
        Some(i) => &t[i + 1..],
        None => t,
    }
}

/// `path.Match`; a malformed pattern matches nothing.
pub fn path_match(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    glob(&p, &n).unwrap_or(false)
}

fn glob(p: &[char], n: &[char]) -> Option<bool> {
    match p.first() {
        None => Some(n.is_empty()),
        Some('*') => {
            let rest = &p[1..];
            for i in 0..=n.len() {
                if glob(rest, &n[i..])? {
                    return Some(true);
                }
                if n.get(i) == Some(&'/') {
                    break;
                }
            }
            Some(false)
        }
        Some('?') => match n.first() {
            Some(&c) if c != '/' => glob(&p[1..], &n[1..]),
            _ => Some(false),
        },
        Some('[') => {
            let (len, hit) = class(p, n.first().copied())?;
            match n.first() {
                Some(&c) if c != '/' && hit => glob(&p[len..], &n[1..]),
                _ => Some(false),
            }
        }
        Some('\\') => {
            let &esc = p.get(1)?;
            match n.first() {
                Some(&c) if c == esc => glob(&p[2..], &n[1..]),
                _ => Some(false),
            }
        }
        Some(&c) => match n.first() {
            Some(&d) if d == c => glob(&p[1..], &n[1..]),
            _ => Some(false),
        },
    }
}

/// A `[...]` class at the start of `p`: its length and whether `c` is in it.
fn class(p: &[char], c: Option<char>) -> Option<(usize, bool)> {
    let mut i = 1;
    let negate = p.get(i) == Some(&'^');
    if negate {
        i += 1;
    }
    let mut hit = false;
    let mut first = true;
    loop {
        match p.get(i) {
            None => return None,
            Some(']') if !first => break,
            _ => {}
        }
        first = false;
        let (lo, next) = class_char(p, i)?;
        i = next;
        let mut hi = lo;
        if p.get(i) == Some(&'-') {
            let (h, next) = class_char(p, i + 1)?;
            hi = h;
            i = next;
        }
        if c.is_some_and(|c| lo <= c && c <= hi) {
            hit = true;
        }
    }
    Some((i + 1, hit != negate))
}

fn class_char(p: &[char], i: usize) -> Option<(char, usize)> {
    match p.get(i)? {
        '\\' => p.get(i + 1).map(|&c| (c, i + 2)),
        '-' | ']' => None,
        &c => Some((c, i + 1)),
    }
}

/// `json.Encoder` with `SetIndent("", "  ")`: two-space indent, `<`, `>`, `&`,
/// U+2028 and U+2029 escaped, a trailing newline.
pub fn json(v: &Value) -> String {
    let text = serde_json::to_string_pretty(v).unwrap_or_default();
    let mut out = String::with_capacity(text.len() + 1);
    for c in text.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out.push('\n');
    out
}

/// A float as Go's encoder writes it: shortest form, no exponent in range.
pub fn num_f64(f: f64) -> Value {
    format!("{f}")
        .parse::<serde_json::Number>()
        .map_or(Value::Null, Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(fmt_dur(999), "999ms");
        assert_eq!(fmt_dur(30_000), "30.0s");
        assert_eq!(fmt_dur(1_250), "1.2s");
        assert_eq!(fmt_dur(61_000), "1m01s");
        assert_eq!(fmt_dur(3_660_000), "1h01m");
        assert_eq!(fmt_bytes(1536), "1.5K");
        assert_eq!(fmt_bytes(3 << 20), "3.0M");
        assert_eq!(go_duration(30_000), "30s");
        assert_eq!(go_duration(90_500), "1m30.5s");
        assert_eq!(go_duration(3_600_000), "1h0m0s");
        assert_eq!(parse_duration_ms("1m30s"), Some(90_000));
        assert_eq!(parse_duration_ms("1.5s"), Some(1_500));
        assert_eq!(parse_duration_ms(".5h"), Some(1_800_000));
        assert_eq!(parse_duration_ms("-2ms"), Some(-2));
        assert_eq!(parse_duration_ms("1500us"), Some(1));
        assert_eq!(parse_duration_ms("0"), Some(0));
        for bad in ["", "5", "s", "1x", "1..5s", "."] {
            assert_eq!(parse_duration_ms(bad), None, "{bad}");
        }
    }

    #[test]
    fn path_helpers() {
        assert_eq!(base("/usr/bin/git"), "git");
        assert_eq!(base("git/"), "git");
        assert_eq!(base(""), ".");
        assert_eq!(base("//"), "/");
        assert!(path_match("bash:agent-manager*", "bash:agent-manager wait"));
        assert!(path_match(
            "mcp__agent-manager__*",
            "mcp__agent-manager__send"
        ));
        assert!(!path_match("a*", "a/b"));
        assert!(path_match("[a-c]?", "bx"));
        assert!(!path_match("[^a-c]?", "bx"));
        assert!(!path_match("[a-", "a"));
        assert!(path_match("Read", "Read"));
    }

    #[test]
    fn go_json_escapes_and_floats() {
        let v = serde_json::json!({"a": "<&>", "f": num_f64(66.7), "z": num_f64(0.0), "e": []});
        assert_eq!(
            json(&v),
            "{\n  \"a\": \"\\u003c\\u0026\\u003e\",\n  \"f\": 66.7,\n  \"z\": 0,\n  \"e\": []\n}\n"
        );
    }
}
