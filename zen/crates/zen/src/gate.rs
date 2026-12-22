//! zen-gate: flag banned ways to get a branch green, in the lines
//! `git diff <base>...HEAD` adds. `.zen-gate-allow` lists accepted exceptions.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use zen_core::{args, out, py};

const HELP: &str = "Scan a branch diff for skipped tests, bypasses and other fake greens.

usage: zen-gate [--base dev] [--json]

Exit codes: 0 clean, 1 hits, 2 git error.
";
const ALLOW_FILE: &str = ".zen-gate-allow";
const DOC_SUFFIXES: [&str; 5] = [".md", ".mdx", ".txt", ".rst", ".typ"];

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid built-in pattern")
}

static TEST_PATH: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(^|/)(tests?|__tests__|spec)/|(^|/)test_[^/]+\.py$|_test\.(py|go)$|\.(test|spec)\.[cm]?[jt]sx?$",
    )
});
static FIXTURE_PATH: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)fixture|(^|/)seeds?[/.]|conftest\.py$|__mocks__/"));
static TEST_CASE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^\s*(?:it|test)(?:\.each\b[^(]*)?\s*\(|^\s*(?:async\s+)?def\s+test_|^\s*func\s+Test[A-Z_]|^\s*#\[(?:tokio::)?test\]",
    )
});
static LINE_RULES: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        (
            "skip-focus",
            re(
                r"\.only\s*\(|\b(?:it|test|describe|context|suite)\.skip\b|\.skip\s*\(|\bx(?:it|describe|test)\s*\(|@pytest\.mark\.skip|\bt\.Skip(?:Now|f)?\(|#\[ignore\]",
            ),
        ),
        (
            "timeout-bump",
            re(r"testTimeout|jest\.setTimeout|--timeout\b"),
        ),
        (
            "auth-bypass",
            re(r"(?i)service_role|bypass_?rls|row_security\s*=\s*off"),
        ),
        (
            "empty-catch",
            re(
                r"\bcatch\s*(?:\([^)]*\))?\s*\{\s*\}|^\s*except(?:\s+(?:Base)?Exception\b[^:]*)?\s*:\s*pass\b",
            ),
        ),
    ]
});
static ADMIN_CLIENT: LazyLock<Regex> =
    LazyLock::new(|| re(r"\b(?:systemCtx|systemDb|\w*[aA]dmin(?:Client|Db)\w*)\b"));
static OPEN_CATCH: LazyLock<Regex> = LazyLock::new(|| re(r"\bcatch\s*(?:\([^)]*\))?\s*\{\s*$"));
static OPEN_EXCEPT: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*except(?:\s+(?:Base)?Exception\b[^:]*)?\s*:\s*$"));
static MOCK: LazyLock<Regex> = LazyLock::new(|| re(r#"\b(?:vi|jest)\.mock\(\s*['"]([^'"]+)['"]"#));
static SHORTCUT: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bshortcut:"));
static HUNK: LazyLock<Regex> = LazyLock::new(|| re(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@"));
static CODE_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| re(r"\.(?:[cm]?[jt]sx?|py|go|rs|vue|svelte)$"));

struct Hit {
    file: String,
    line: u64,
    rule: &'static str,
    text: String,
}

impl Hit {
    fn new(file: &str, line: u64, rule: &'static str, text: &str) -> Self {
        Self {
            file: file.into(),
            line,
            rule,
            text: text.into(),
        }
    }

    fn label(&self) -> String {
        format!("{}:{} {}", self.file, self.line, self.rule)
    }

    fn to_json(&self) -> Value {
        json!({"file": self.file, "line": self.line, "rule": self.rule, "text": self.text})
    }
}

struct FileDiff {
    path: String,
    status: char,
    added: Vec<(u64, String)>,
    removed: Vec<String>,
}

fn parse_diff(text: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut new_line = 0;
    let mut in_hunk = false;
    for raw in py::splitlines(text) {
        if raw.starts_with("diff --git ") {
            files.push(FileDiff {
                path: raw.split_once(" b/").map_or(raw, |(_, p)| p).into(),
                status: 'M',
                added: Vec::new(),
                removed: Vec::new(),
            });
            in_hunk = false;
            continue;
        }
        let Some(cur) = files.last_mut() else {
            continue;
        };
        if let Some(m) = HUNK.captures(raw) {
            new_line = m[3].parse().unwrap_or(0);
            in_hunk = true;
        } else if !in_hunk {
            if raw.starts_with("deleted file mode") {
                cur.status = 'D';
            } else if raw.starts_with("new file mode") {
                cur.status = 'A';
            } else if let Some(path) = raw.strip_prefix("+++ b/") {
                cur.path = path.strip_suffix('\t').unwrap_or(path).into();
            } else if let Some(path) = raw.strip_prefix("rename to ") {
                cur.path = path.into();
            }
        } else if let Some(line) = raw.strip_prefix('+') {
            cur.added.push((new_line, line.into()));
            new_line += 1;
        } else if let Some(line) = raw.strip_prefix('-') {
            cur.removed.push(line.into());
        }
    }
    files
}

fn is_test_path(path: &str) -> bool {
    TEST_PATH.is_match(path)
}

fn is_doc(path: &str) -> bool {
    let lower = path.to_lowercase();
    DOC_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

fn module_key(path: &str) -> String {
    let bare = CODE_SUFFIX.replace(path, "");
    bare.strip_suffix("/index").unwrap_or(&bare).to_string()
}

/// `posixpath.normpath` of a relative path.
fn normpath(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    match (path.starts_with('/'), joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".into(),
        _ => joined,
    }
}

/// Repo-relative module key for a mock specifier; None for packages.
fn mock_target(spec: &str, from_file: &str) -> Option<String> {
    if spec.starts_with('.') {
        let dir = from_file.rsplit_once('/').map_or("", |(d, _)| d);
        let joined = if dir.is_empty() {
            spec.to_string()
        } else {
            format!("{dir}/{spec}")
        };
        return Some(module_key(&normpath(&joined)));
    }
    ["@/", "~/", "#/", "src/"]
        .iter()
        .find_map(|alias| spec.strip_prefix(alias))
        .map(module_key)
}

fn scan(files: &[FileDiff]) -> (Vec<Hit>, Vec<Hit>) {
    let mut hits = Vec::new();
    let mut followups = Vec::new();
    let mut changed: Vec<(String, &str)> = Vec::new();
    for f in files {
        if f.status != 'D' && !is_test_path(&f.path) {
            let key = module_key(&f.path);
            match changed.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = &f.path,
                None => changed.push((key, &f.path)),
            }
        }
    }
    let mut names = HashMap::<&str, (usize, usize)>::new();
    for f in files {
        if is_test_path(&f.path) && !is_doc(&f.path) {
            let name = f.path.rsplit('/').next().unwrap_or(&f.path);
            let counts = names.entry(name).or_default();
            match f.status {
                'A' => counts.0 += 1,
                'D' => counts.1 += 1,
                _ => {}
            }
        }
    }
    let (mut cases_added, mut cases_removed) = (0, 0);
    let mut removed_by_file: Vec<&str> = Vec::new();
    let cases = |lines: &[String]| lines.iter().filter(|t| TEST_CASE.is_match(t)).count();

    for f in files {
        if is_doc(&f.path) {
            continue;
        }
        if f.status == 'D' {
            if is_test_path(&f.path)
                && names.get(f.path.rsplit('/').next().unwrap_or(&f.path)) != Some(&(1, 1))
            {
                hits.push(Hit::new(&f.path, 0, "test-deleted", ""));
            }
            continue;
        }
        for (line, text) in &f.added {
            let trimmed = text.trim();
            for (rule, pattern) in LINE_RULES.iter() {
                if pattern.is_match(text) {
                    hits.push(Hit::new(&f.path, *line, rule, trimmed));
                }
            }
            if ADMIN_CLIENT.is_match(text) && !FIXTURE_PATH.is_match(&f.path) {
                hits.push(Hit::new(&f.path, *line, "auth-bypass", trimmed));
            }
            if SHORTCUT.is_match(text) {
                followups.push(Hit::new(&f.path, *line, "shortcut", trimmed));
            }
        }
        for pair in f.added.windows(2) {
            let ((line, text), (next_line, next)) = (&pair[0], &pair[1]);
            if *next_line != line + 1 {
                continue;
            }
            let closes = next.trim();
            if (OPEN_CATCH.is_match(text) && closes.starts_with('}'))
                || (OPEN_EXCEPT.is_match(text) && closes == "pass")
            {
                hits.push(Hit::new(&f.path, *line, "empty-catch", text.trim()));
            }
        }
        if is_test_path(&f.path) {
            for (line, text) in &f.added {
                for spec in MOCK
                    .captures_iter(text)
                    .map(|c| c.get(1).map_or("", |m| m.as_str()))
                {
                    let Some(key) = mock_target(spec, &f.path) else {
                        continue;
                    };
                    let suffix = format!("/{key}");
                    if let Some((_, path)) = changed
                        .iter()
                        .find(|(k, _)| *k == key || k.ends_with(&suffix))
                    {
                        let detail = format!("{spec} -> {path}");
                        hits.push(Hit::new(&f.path, *line, "mock-changed", &detail));
                    }
                }
            }
            let added = f
                .added
                .iter()
                .filter(|(_, t)| TEST_CASE.is_match(t))
                .count();
            let removed = cases(&f.removed);
            cases_added += added;
            cases_removed += removed;
            if removed > added {
                removed_by_file.push(&f.path);
            }
        }
    }

    for f in files {
        if f.status == 'D' && is_test_path(&f.path) && !is_doc(&f.path) {
            let removed = cases(&f.removed);
            cases_removed += removed;
            if removed > 0 {
                removed_by_file.push(&f.path);
            }
        }
    }
    if cases_removed > cases_added {
        let detail = format!("-{cases_removed}/+{cases_added}");
        if removed_by_file.is_empty() {
            removed_by_file.push("(diff)");
        }
        for path in removed_by_file {
            hits.push(Hit::new(path, 0, "tests-removed", &detail));
        }
    }
    hits.sort_by(|a, b| (&a.file, a.line, a.rule).cmp(&(&b.file, b.line, b.rule)));
    (hits, followups)
}

/// `fnmatch.translate`: `*` crosses `/`, an unclosed `[` is literal.
fn glob(pattern: &str) -> Option<Regex> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::from("^(?s:");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => out.push_str(".*"),
            '?' => out.push('.'),
            '[' => {
                let mut j = i;
                if chars.get(j) == Some(&'!') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                while j < chars.len() && chars[j] != ']' {
                    j += 1;
                }
                if j >= chars.len() {
                    out.push_str("\\[");
                    continue;
                }
                let (negated, start) = if chars[i] == '!' {
                    (true, i + 1)
                } else {
                    (false, i)
                };
                out.push('[');
                if negated {
                    out.push('^');
                }
                for (n, &m) in chars[start..j].iter().enumerate() {
                    if matches!(m, '\\' | '[' | ']' | '&' | '~') || (m == '^' && n == 0) {
                        out.push('\\');
                    }
                    out.push(m);
                }
                out.push(']');
                i = j + 1;
            }
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out.push_str(")$");
    Regex::new(&out).ok()
}

/// `<path glob> [rule]` per line; no rule means every rule.
fn parse_allow(text: &str) -> Vec<(Regex, String)> {
    py::splitlines(text)
        .into_iter()
        .filter_map(|line| {
            let mut parts = line.split('#').next()?.split_whitespace();
            let pattern = glob(parts.next()?)?;
            Some((pattern, parts.next().unwrap_or("").to_string()))
        })
        .collect()
}

fn allowed(hit: &Hit, allow: &[(Regex, String)]) -> bool {
    allow
        .iter()
        .any(|(path, rule)| path.is_match(&hit.file) && (rule.is_empty() || rule == hit.rule))
}

fn branch_diff(base: &str) -> Result<String, String> {
    let range = format!("{base}...HEAD");
    let done = Command::new("git")
        .args(["diff", "--unified=0", "--no-color", "--no-ext-diff", &range])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if done.status.success() {
        return Ok(String::from_utf8_lossy(&done.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&done.stderr).trim().to_string();
    Err(if err.is_empty() {
        format!("git diff {range} failed")
    } else {
        err
    })
}

fn gate(base: &str) -> Result<(Vec<Hit>, Vec<Hit>), String> {
    let (mut hits, mut followups) = scan(&parse_diff(&branch_diff(base)?));
    let allow = match fs::read_to_string(ALLOW_FILE) {
        Ok(text) => parse_allow(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{ALLOW_FILE}: {e}")),
    };
    hits.retain(|h| !allowed(h, &allow));
    followups.retain(|h| !allowed(h, &allow));
    Ok((hits, followups))
}

pub fn run(raw: Vec<OsString>) -> i32 {
    let parsed = args::parse(&args::text(raw), &["--json", "--help"], &["--base"]);
    let p = match parsed {
        Ok(p) if p.flag("--help") => {
            out::print(HELP);
            return 0;
        }
        Ok(p) if p.pos.is_empty() => p,
        Ok(p) => return out::fail("zen-gate", &format!("unexpected argument {}", p.pos[0]), 2),
        Err(e) => return out::fail("zen-gate", &e, 2),
    };
    let (hits, followups) = match gate(p.value("--base").unwrap_or("dev")) {
        Ok(r) => r,
        Err(e) => return out::fail("zen-gate", &e, 2),
    };
    if p.flag("--json") {
        let report = json!({
            "clean": hits.is_empty(),
            "hits": hits.iter().map(Hit::to_json).collect::<Vec<_>>(),
            "followups": followups.iter().map(Hit::to_json).collect::<Vec<_>>(),
        });
        out::print(&format!("{}\n", py::dumps(&report, None)));
    } else {
        for hit in &hits {
            out::print(&format!("{}\n", hit.label()));
        }
        for f in &followups {
            out::print(&format!("{} (follow-up)\n", f.label()));
        }
    }
    i32::from(!hits.is_empty())
}
