//! The status line: sprite on the left, session info on the right.
//! Always exits 0 and prints what it has; a non-zero exit blanks the line.

use crate::{git, quota, sprite, state};
use serde_json::{Map, Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const CYAN: &str = "\x1b[1;38;2;156;207;216m";
const BLUE: &str = "\x1b[1;38;2;49;116;143m";
const LOVE: &str = "\x1b[1;38;2;235;111;146m";
const GOLD: &str = "\x1b[1;38;2;246;193;119m";
const DIM: &str = "\x1b[2;38;2;224;222;244m";
const DGOLD: &str = "\x1b[2;38;2;246;193;119m";
const RST: &str = "\x1b[0m";

#[derive(Default)]
struct Fields {
    cwd: String,
    model: String,
    ctx: String,
    quota: String,
    effort: String,
    fast: String,
    session: String,
    quota_json: Option<Map<String, Value>>,
}

/// Indexing as jq does: null passes through, a non-object is an error.
fn idx<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    static NULL: Value = Value::Null;
    match v {
        Value::Null => Some(&NULL),
        Value::Object(o) => Some(o.get(key).unwrap_or(&NULL)),
        _ => None,
    }
}

fn path<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(v, |v, k| idx(v, k))
}

/// jq's `//`: null and false fall through to the alternative.
fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::Null => Some(String::new()),
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn percent(v: &Value) -> Option<String> {
    match v {
        Value::Null | Value::Bool(false) => Some("0".into()),
        Value::Number(n) => Some(format!("{}", n.as_f64()?.floor())),
        _ => None,
    }
}

fn window(v: &Value) -> Option<Value> {
    let w = if truthy(v) { v } else { &json!({}) };
    Some(json!({
        "used_percentage": idx(w, "used_percentage")?,
        "resets_at": idx(w, "resets_at")?,
    }))
}

fn extract(root: &Value, now: i64) -> Option<Fields> {
    let cwd = [
        path(root, &["cwd"])?,
        path(root, &["workspace", "current_dir"])?,
    ]
    .into_iter()
    .find(|v| truthy(v))
    .map_or(Some(String::new()), text)?;
    let quota_json = match path(root, &["rate_limits"])? {
        v if !truthy(v) => None,
        rl => {
            let mut m = Map::new();
            m.insert("five_hour".into(), window(idx(rl, "five_hour")?)?);
            m.insert("seven_day".into(), window(idx(rl, "seven_day")?)?);
            m.insert("updated_at".into(), json!(now));
            Some(m)
        }
    };
    let fast = path(root, &["fast_mode"])?;
    Some(Fields {
        cwd,
        model: text(path(root, &["model", "display_name"])?)?,
        ctx: percent(path(root, &["context_window", "used_percentage"])?)?,
        quota: percent(path(
            root,
            &["rate_limits", "five_hour", "used_percentage"],
        )?)?,
        effort: text(path(root, &["effort", "level"])?)?,
        fast: if truthy(fast) {
            text(fast)?
        } else {
            "false".into()
        },
        session: match path(root, &["session_id"])? {
            v if truthy(v) => text(v)?,
            _ => "default".into(),
        },
        quota_json,
    })
}

/// The first JSON value on stdin, as jq reads it; anything else leaves every
/// field empty.
fn parse(input: &[u8], now: i64) -> Fields {
    serde_json::Deserializer::from_slice(input)
        .into_iter::<Value>()
        .next()
        .and_then(Result::ok)
        .and_then(|v| extract(&v, now))
        .unwrap_or_default()
}

struct Rows {
    lines: [String; 3],
    len: [usize; 3],
    budget: usize,
    one_row: bool,
}

impl Rows {
    /// Adds a segment unless it would overflow the budget. With the sprite
    /// hidden every segment lands on row 0.
    fn seg(&mut self, row: usize, plain: &str, colored: &str) {
        let r = if self.one_row { 0 } else { row };
        let sep = usize::from(self.len[r] > 0);
        let width = plain.chars().count();
        if self.len[r] + sep + width > self.budget {
            return;
        }
        if sep == 1 {
            self.lines[r].push(' ');
        }
        self.lines[r].push_str(colored);
        self.len[r] += sep + width;
    }
}

fn basename(cwd: &str) -> &str {
    let trimmed = cwd.trim_end_matches('/');
    if trimmed.is_empty() && !cwd.is_empty() {
        return "/";
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn render(
    f: &Fields,
    state: &str,
    tick: u64,
    hidden: bool,
    cols: i64,
    branch: &str,
    dirty: bool,
) -> String {
    let rows = if hidden { 1 } else { 3 };
    let budget = if hidden {
        cols - 2
    } else {
        cols - sprite::WIDTH as i64 - 4
    };
    let mut r = Rows {
        lines: Default::default(),
        len: [0; 3],
        budget: budget.max(8) as usize,
        one_row: hidden,
    };

    let dir = basename(&f.cwd);
    r.seg(0, dir, &format!("{CYAN}{dir}{RST}"));
    if !branch.is_empty() {
        r.seg(
            0,
            &format!("git:{branch}"),
            &format!("{BLUE}git:{LOVE}{branch}{RST}"),
        );
        if dirty {
            r.seg(0, "✗", &format!("{GOLD}✗{RST}"));
        }
    }

    if !f.model.is_empty() {
        r.seg(1, &f.model, &format!("{DGOLD}{}{RST}", f.model));
    }
    if f.fast == "true" {
        r.seg(1, "⚡", &format!("{GOLD}⚡{RST}"));
    }
    if !f.effort.is_empty() && f.effort != "medium" {
        r.seg(1, &f.effort, &format!("{DIM}{}{RST}", f.effort));
    }
    let ctx = format!("ctx:{}%", f.ctx);
    r.seg(1, &ctx, &format!("{DIM}{ctx}{RST}"));

    let q = format!("quota:{}%", f.quota);
    r.seg(2, &q, &format!("{DIM}{q}{RST}"));
    match state {
        "working" => r.seg(2, "working", &format!("{GOLD}working{RST}")),
        "waiting" => r.seg(2, "needs you", &format!("{LOVE}needs you{RST}")),
        _ => r.seg(2, "idle", &format!("{DIM}idle{RST}")),
    }

    if rows == 1 {
        return format!("{}\n", r.lines[0]);
    }
    let sprite_rows = sprite::render(sprite::frame(state, tick));
    let mut out = String::new();
    for (sp, line) in sprite_rows.iter().zip(&r.lines) {
        out.push_str(&format!("{sp}  {line}\n"));
    }
    out
}

fn run() -> String {
    let mut input = Vec::new();
    let _ = std::io::stdin().lock().read_to_end(&mut input);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut f = parse(&input, now);
    if f.cwd.is_empty() {
        f.cwd = std::env::var("PWD")
            .ok()
            .filter(|p| !p.is_empty())
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
    }
    if f.session.is_empty() {
        f.session = "default".into();
    }
    let dir = state::clawd_dir();

    if let Some(new) = &f.quota_json
        && let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty())
    {
        let file = PathBuf::from(home).join(".cache/zen/claude-quota.json");
        if now - state::mtime(&file).unwrap_or(0) >= 10 {
            quota::write(&file, new);
        }
    }

    let (branch, dirty) = git::cached(&dir, &f.cwd, now);
    let hidden = state::hidden();
    let session = f.session.as_bytes();
    let st = state::get_state(&dir, session, now);
    let tick = if hidden {
        0
    } else {
        state::next_tick(&dir, session)
    };
    let cols = std::env::var("COLUMNS")
        .ok()
        .filter(|c| !c.is_empty())
        .map_or(100, |c| c.trim().parse().unwrap_or(0));
    render(&f, &st, tick, hidden, cols, &branch, dirty)
}

pub fn main() {
    let out = std::panic::catch_unwind(run).unwrap_or_default();
    let _ = std::io::stdout().write_all(out.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basename_rules() {
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(basename("/"), "/");
        assert_eq!(basename("///"), "/");
        assert_eq!(basename("plain"), "plain");
    }

    #[test]
    fn empty_object_gets_defaults_and_bad_json_is_blank() {
        let f = parse(b"{}", 1);
        assert_eq!(
            (f.ctx.as_str(), f.quota.as_str(), f.session.as_str()),
            ("0", "0", "default")
        );
        let f = parse(b"nope", 1);
        assert_eq!((f.ctx.as_str(), f.session.as_str()), ("", ""));
    }

    #[test]
    fn extracts_fields_and_floors_percentages() {
        let f = parse(
            br#"{"cwd":"/x","model":{"display_name":"M"},"context_window":{"used_percentage":37.9},
            "rate_limits":{"five_hour":{"used_percentage":12.4,"resets_at":1}},"fast_mode":true,"session_id":"s"}"#,
            5,
        );
        assert_eq!(
            (
                f.cwd.as_str(),
                f.model.as_str(),
                f.ctx.as_str(),
                f.quota.as_str()
            ),
            ("/x", "M", "37", "12")
        );
        assert_eq!((f.fast.as_str(), f.session.as_str()), ("true", "s"));
        let q = serde_json::to_string(&f.quota_json.unwrap()).unwrap();
        assert_eq!(
            q,
            r#"{"five_hour":{"used_percentage":12.4,"resets_at":1},"seven_day":{"used_percentage":null,"resets_at":null},"updated_at":5}"#
        );
    }

    #[test]
    fn budget_skips_a_segment_that_does_not_fit_but_keeps_later_ones() {
        let mut r = Rows {
            lines: Default::default(),
            len: [0; 3],
            budget: 10,
            one_row: false,
        };
        r.seg(1, "toolongsegment", "A");
        r.seg(1, "ok", "B");
        assert_eq!(r.lines[1], "B");
    }
}
