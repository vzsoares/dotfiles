//! The header's quota segment, read from ~/.cache/zen/quota.json (`zen quota
//! collect`), else from the statusline's claude-quota.json.

use std::fs;
use std::path::Path;

use chrono::{DateTime, Local, TimeZone, Utc};
use ratatui::style::Style;
use ratatui::text::Span;
use serde_json::Value;
use zen_inbox::store::{age, stamp_of};

use crate::line::{BANNER, FAIL, FAINT, L, PLAIN, cells, cut_line};

/// Older provider data is dimmed with its age.
const STALE_SECS: i64 = 15 * 60;
const GAP: &str = "  ·  ";

#[derive(Clone, Debug, PartialEq)]
struct Window {
    name: String,
    used: f64,
    resets_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Provider {
    id: String,
    /// ok, missing, or none (no collector).
    source: String,
    updated_at: Option<i64>,
    windows: Vec<Window>,
    limit_reached: bool,
}

/// Every provider's usage; None when no file could be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quota(Option<Vec<Provider>>);

type Spans = Vec<Span<'static>>;

pub fn read(path: &Path, claude: &Path) -> Quota {
    let json = |p: &Path| -> Option<Value> { serde_json::from_slice(&fs::read(p).ok()?).ok() };
    if let Some(v) = json(path).filter(Value::is_object) {
        return Quota(Some(
            v.get("providers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(provider)
                .collect(),
        ));
    }
    Quota(
        json(claude)
            .filter(Value::is_object)
            .map(|v| vec![claude_only(&v)]),
    )
}

fn text(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn int(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(Value::as_i64)
}

fn provider(v: &Value) -> Provider {
    Provider {
        id: text(v, "id"),
        source: text(v, "source"),
        updated_at: int(v, "updated_at"),
        windows: v
            .get("windows")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|w| Window {
                name: text(w, "name"),
                used: w.get("used_pct").and_then(Value::as_f64).unwrap_or(0.0),
                resets_at: int(w, "resets_at").unwrap_or(0),
            })
            .collect(),
        limit_reached: v.get("limit_reached").and_then(Value::as_bool) == Some(true),
    }
}

fn claude_only(v: &Value) -> Provider {
    let windows: Vec<Window> = [("5h", "five_hour"), ("week", "seven_day")]
        .into_iter()
        .filter_map(|(name, key)| {
            let w = v.get(key)?;
            Some(Window {
                name: name.into(),
                used: w.get("used_percentage").and_then(Value::as_f64)?,
                resets_at: int(w, "resets_at").unwrap_or(0),
            })
        })
        .collect();
    Provider {
        id: "claude".into(),
        source: "ok".into(),
        updated_at: int(v, "updated_at").filter(|t| *t != 0),
        limit_reached: windows.iter().any(|w| w.used >= 100.0),
        windows,
    }
}

fn unix(t: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(t, 0).single().unwrap_or_default()
}

fn local(t: i64, fmt: &str) -> String {
    unix(t).with_timezone(&Local).format(fmt).to_string()
}

impl Window {
    fn passed(&self, now: DateTime<Utc>) -> bool {
        self.resets_at > 0 && now >= unix(self.resets_at)
    }

    /// `5h 42%`, with ` · resets 15:20` when full; `5h reset` once its reset
    /// has passed.
    fn part(&self, now: DateTime<Utc>, full: bool) -> String {
        if self.passed(now) {
            return format!("{} reset", self.name);
        }
        let mut s = format!("{} {:.0}%", self.name, self.used.floor());
        if full && self.resets_at > 0 {
            let fmt = if self.name == "week" { "%a" } else { "%H:%M" };
            s += &format!(" · resets {}", local(self.resets_at, fmt));
        }
        s
    }

    fn level(&self) -> Style {
        if self.used >= 95.0 {
            FAIL
        } else if self.used >= 80.0 {
            BANNER
        } else {
            PLAIN
        }
    }
}

impl Provider {
    /// `⚠ claude limit hit · back 15:22` while the limit still holds.
    fn warning(&self, now: DateTime<Utc>) -> Option<String> {
        let hit: Vec<&Window> = self
            .windows
            .iter()
            .filter(|w| w.used >= 100.0 && !w.passed(now))
            .collect();
        // A window at 100 % whose reset passed means the limit lifted, whatever the flag says.
        let flagged = self.limit_reached
            && self.windows.iter().all(|w| w.used < 100.0)
            && (self.windows.is_empty() || self.windows.iter().any(|w| !w.passed(now)));
        if hit.is_empty() && !flagged {
            return None;
        }
        let back = hit.iter().map(|w| w.resets_at).max().unwrap_or(0);
        let mut s = format!("⚠ {} limit hit", self.id);
        if back > 0 {
            s += &format!(" · back {}", local(back, "%H:%M"));
        }
        Some(s)
    }

    fn segment(&self, now: DateTime<Utc>, full: bool) -> Spans {
        let dim = |s: String| Span::styled(s, FAINT);
        if self.source == "none" || (self.source == "ok" && self.windows.is_empty()) {
            return vec![dim(format!("{} ?", self.id))];
        }
        if self.source != "ok" {
            return vec![dim(format!("{} n/a", self.id))];
        }
        let old = self
            .updated_at
            .filter(|t| (now - unix(*t)).num_seconds() > STALE_SECS);
        let mut out = vec![dim(format!("{} ", self.id))];
        for (i, w) in self.windows.iter().enumerate() {
            if i > 0 {
                out.push(dim(" · ".into()));
            }
            let st = if old.is_some() || w.passed(now) {
                FAINT
            } else {
                w.level()
            };
            out.push(Span::styled(w.part(now, full), st));
        }
        if let Some(t) = old {
            out.push(dim(format!(" · {} old", age(&stamp_of(unix(t)), now))));
        }
        out
    }
}

fn join(parts: &[Spans]) -> L {
    let mut out = L::default();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.spans.push(Span::styled(GAP, FAINT));
        }
        out.spans.extend(p.iter().cloned());
    }
    out
}

impl Quota {
    fn warnings(&self, now: DateTime<Utc>) -> Vec<Spans> {
        self.0
            .iter()
            .flatten()
            .filter_map(|p| p.warning(now))
            .map(|w| vec![Span::styled(w, FAIL)])
            .collect()
    }

    /// How wide the limit warnings alone are, 0 when there are none.
    pub fn warn_width(&self, now: DateTime<Utc>) -> usize {
        join(&self.warnings(now)).width()
    }

    /// The segment in at most `width` cells, empty when it does not fit.
    /// Warnings come first and are never dropped; the providers shorten, then
    /// go from the right.
    pub fn line(&self, now: DateTime<Utc>, width: usize) -> L {
        let Some(providers) = &self.0 else {
            let s = "quota n/a";
            return if cells(s) <= width {
                Span::styled(s, FAINT).into()
            } else {
                L::default()
            };
        };
        let warns = self.warnings(now);
        let with = |n: usize, full: bool| {
            let mut parts = warns.clone();
            parts.extend(providers[..n].iter().map(|p| p.segment(now, full)));
            join(&parts)
        };
        let full = with(providers.len(), true);
        if full.width() <= width {
            return full;
        }
        for n in (0..=providers.len()).rev() {
            let l = with(n, false);
            if l.width() <= width {
                return l;
            }
        }
        cut_line(join(&warns), width, "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::text_of;
    use serde_json::json;

    fn at() -> DateTime<Utc> {
        unix(1_800_000_000)
    }

    fn quota(providers: Value) -> Quota {
        Quota(
            providers
                .as_array()
                .map(|v| v.iter().map(provider).collect()),
        )
    }

    fn sample(used: f64, resets: i64) -> Quota {
        quota(json!([
            {"id": "claude", "source": "ok", "updated_at": 1_800_000_000i64 - 60,
             "windows": [{"name": "5h", "used_pct": used, "resets_at": resets},
                         {"name": "week", "used_pct": 63.9, "resets_at": null}]},
            {"id": "codex", "source": "missing"},
            {"id": "agy", "source": "none"},
        ]))
    }

    #[test]
    fn shortens_then_drops_from_the_right() {
        let q = sample(42.7, 0);
        let s = |w: usize| text_of(&q.line(at(), w));
        assert_eq!(s(80), "claude 5h 42% · week 63%  ·  codex n/a  ·  agy ?");
        assert_eq!(s(40), "claude 5h 42% · week 63%  ·  codex n/a");
        assert_eq!(s(30), "claude 5h 42% · week 63%");
        assert_eq!(s(10), "");
        assert_eq!(text_of(&Quota(None).line(at(), 9)), "quota n/a");
        assert_eq!(text_of(&Quota(None).line(at(), 8)), "");
    }

    #[test]
    fn a_limit_hit_survives_any_width_until_its_reset() {
        let q = sample(100.0, 1_800_000_000 + 3600);
        for w in 0..60 {
            let l = q.line(at(), w);
            assert!(l.width() <= w);
            assert!(
                "⚠ claude limit hit".starts_with(&text_of(&l)) || w > 18,
                "{w}"
            );
        }
        assert!(q.warn_width(at()) > 0);
        assert_eq!(sample(100.0, 1_800_000_000).warn_width(at()), 0);
        let flagged = |windows: Value| {
            quota(json!([{"id": "x", "source": "ok", "limit_reached": true, "windows": windows}]))
                .warn_width(at())
        };
        assert!(flagged(json!([])) > 0);
        assert!(flagged(json!([{"name": "5h", "used_pct": 10.0, "resets_at": null}])) > 0);
        assert_eq!(
            flagged(json!([{"name": "5h", "used_pct": 10.0, "resets_at": 5}])),
            0
        );
    }

    #[test]
    fn levels_and_staleness() {
        let style = |used: f64| sample(used, 0).line(at(), 80).spans[1].style;
        assert_eq!(style(79.9), PLAIN);
        assert_eq!(style(80.0), BANNER);
        assert_eq!(style(94.9), BANNER);
        assert_eq!(style(95.0), FAIL);
        let later = at() + chrono::Duration::seconds(STALE_SECS - 60);
        assert!(!text_of(&sample(42.0, 0).line(later, 80)).contains("old"));
        let late = text_of(&sample(42.0, 0).line(later + chrono::Duration::seconds(1), 80));
        assert!(late.contains("week 63% · 15m old"), "{late}");
    }

    #[test]
    fn a_missing_or_broken_quota_file_falls_back_to_the_claude_one() {
        let dir = std::env::temp_dir().join(format!("zen-quota-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (main, claude) = (dir.join("quota.json"), dir.join("claude-quota.json"));
        assert!(read(&main, &claude).0.is_none());
        std::fs::write(&claude, r#"{"five_hour":{"used_percentage":7}}"#).expect("claude");
        let ids = || -> Vec<String> {
            read(&main, &claude)
                .0
                .into_iter()
                .flatten()
                .map(|p| p.id)
                .collect()
        };
        assert_eq!(ids(), ["claude"]);
        std::fs::write(&main, "{not json").expect("main");
        assert_eq!(ids(), ["claude"]);
        std::fs::write(&main, r#"{"providers":[{"id":"codex"}]}"#).expect("main");
        assert_eq!(ids(), ["codex"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
