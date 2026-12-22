//! zen-env: resolve `.env.example` parameters from AWS SSM into `.env` (port
//! of scripts/env-build.py). SSM is read through the `aws` CLI.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use zen_core::args;
use zen_core::out::print;
use zen_core::paths::which;
use zen_core::py;

use crate::gum::{self, expanduser, py_path};

const USAGE: &str = "Usage: zen-env [OPTIONS]";
const HELP: &str = "Usage: zen-env [OPTIONS]

Options:
  -i, --input PATH    Template file  [default: .env.example]
  -o, --output PATH   Output .env file  [default: .env]
  -e, --env TEXT      Env prefix (dev/prod/...)
  -p, --prefix TEXT   SSM path prefix
  --dry-run           Print without writing
  --profile TEXT      AWS profile
  --region TEXT       AWS region
  -y, --yes           Skip confirmation
  --help              Show this message and exit.
";

static VAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)=(.*)$").expect("a valid built-in pattern")
});
static NEEDS_QUOTE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"[\s#$`"'\\!]"#).expect("a valid built-in pattern"));

fn style(text: &str, color: &str) {
    gum::style(text, &["--foreground", color]);
}

fn info(text: &str) {
    gum::style(text, &["--faint"]);
}

fn fail(text: &str) -> i32 {
    style(text, "196");
    1
}

/// `FOO=` template lines, in order; `None` for comments and blanks.
fn parse_entries(text: &str) -> Vec<(Option<String>, String)> {
    py::splitlines(text)
        .into_iter()
        .map(|raw| (VAR.captures(raw).map(|m| m[1].to_string()), raw.to_string()))
        .collect()
}

fn candidates(key: &str, env: &str, prefix: &str) -> Vec<String> {
    let base = if prefix.is_empty() {
        String::new()
    } else {
        format!("/{}", prefix.trim_matches('/'))
    };
    let mut paths = Vec::new();
    if !env.is_empty() {
        paths.push(format!("{base}/{env}/{key}"));
    }
    paths.push(format!("{base}/{key}"));
    paths
}

fn quote_value(value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else if NEEDS_QUOTE.is_match(value) || value != value.trim() {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

struct Ssm<'a> {
    profile: &'a str,
    region: &'a str,
}

enum Lookup {
    Found(String),
    NotFound,
    Failed(String),
}

impl Ssm<'_> {
    fn get(&self, name: &str) -> Lookup {
        let mut cmd = Command::new("aws");
        cmd.args(["ssm", "get-parameter", "--name", name, "--with-decryption"])
            .args(["--output", "json"]);
        if !self.profile.is_empty() {
            cmd.args(["--profile", self.profile]);
        }
        if !self.region.is_empty() {
            cmd.args(["--region", self.region]);
        }
        let out = match cmd.output() {
            Ok(o) => o,
            Err(e) => return Lookup::Failed(format!("aws: {e}")),
        };
        if out.status.success() {
            let value = serde_json::from_slice::<Value>(&out.stdout)
                .ok()
                .and_then(|v| v.pointer("/Parameter/Value")?.as_str().map(String::from));
            return match value {
                Some(v) => Lookup::Found(v),
                None => Lookup::Failed("unexpected aws output".into()),
            };
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if err.contains("ParameterNotFound") || err.contains("ParameterVersionNotFound") {
            Lookup::NotFound
        } else {
            Lookup::Failed(err)
        }
    }

    /// The value and the path that held it, trying each candidate in order.
    fn fetch(
        &self,
        key: &str,
        env: &str,
        prefix: &str,
    ) -> Result<Option<(String, String)>, String> {
        for path in candidates(key, env, prefix) {
            match self.get(&path) {
                Lookup::Found(v) => return Ok(Some((v, path))),
                Lookup::NotFound => {}
                Lookup::Failed(e) => return Err(e),
            }
        }
        Ok(None)
    }
}

fn usage_error(msg: &str) -> i32 {
    eprintln!("{USAGE}\nTry 'zen-env --help' for help.\n\nError: {msg}");
    2
}

pub fn run(argv: Vec<OsString>) -> i32 {
    let parsed = match args::parse(
        &args::text(argv),
        &["--dry-run", "--yes", "-y", "--help"],
        &[
            "--input",
            "-i",
            "--output",
            "-o",
            "--env",
            "-e",
            "--prefix",
            "-p",
            "--profile",
            "--region",
        ],
    ) {
        Ok(p) => p,
        Err(e) => return usage_error(&e),
    };
    if parsed.flag("--help") {
        print(HELP);
        return 0;
    }
    if !parsed.pos.is_empty() {
        return usage_error(&format!(
            "Got unexpected extra argument ({})",
            parsed.pos.join(" ")
        ));
    }
    let opt = |long: &str, short: &str| {
        parsed
            .value(long)
            .or_else(|| parsed.value(short))
            .unwrap_or_default()
            .to_string()
    };
    let input = py_path(&expanduser(&opt_or(&opt("--input", "-i"), ".env.example")));
    let output = py_path(&expanduser(&opt_or(&opt("--output", "-o"), ".env")));
    let env = opt("--env", "-e");
    let prefix = opt("--prefix", "-p");
    let profile = parsed.value("--profile").unwrap_or_default();
    let region = parsed.value("--region").unwrap_or_default();
    let dry_run = parsed.flag("--dry-run");
    let yes = parsed.flag("--yes") || parsed.flag("-y");

    if which("gum").is_none() {
        eprintln!("Error: gum is required but not found on PATH.");
        return 1;
    }
    if !Path::new(&input).exists() {
        return fail(&format!("Template not found: {input}"));
    }
    let text = match fs::read_to_string(&input) {
        Ok(t) => t,
        Err(e) => return fail(&format!("{input}: {e}")),
    };
    let entries = parse_entries(&text);
    let vars: Vec<(&str, &str)> = entries
        .iter()
        .filter_map(|(k, raw)| Some((k.as_deref()?, raw.as_str())))
        .collect();
    if vars.is_empty() {
        style(&format!("No variables found in {input}"), "214");
        return 0;
    }
    if which("aws").is_none() {
        return fail("aws CLI is required but not found on PATH.");
    }

    let mut hint = String::new();
    if !env.is_empty() {
        hint += &format!("  env={env}");
    }
    if !prefix.is_empty() {
        hint += &format!("  prefix={prefix}");
    }
    info(&format!(
        "Fetching {} parameters from SSM{hint} …",
        vars.len()
    ));

    let ssm = Ssm { profile, region };
    let mut results: Vec<(&str, Option<(String, String)>)> = Vec::new();
    for (key, _) in &vars {
        match ssm.fetch(key, &env, &prefix) {
            Ok(found) => match results.iter_mut().find(|(k, _)| k == key) {
                Some(slot) => slot.1 = found,
                None => results.push((key, found)),
            },
            Err(e) => {
                return fail(&if e.contains("Unable to locate credentials") {
                    "AWS credentials not found. Set AWS_* env vars, ~/.aws/credentials, or use --profile."
                        .to_string()
                } else if e.contains("could not be found") {
                    e
                } else {
                    format!("AWS error: {e}")
                });
            }
        }
    }
    let found = |key: &str| {
        results
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, f)| f.as_ref())
    };

    let mut missing = 0;
    for (key, raw) in &vars {
        let default = VAR
            .captures(raw)
            .map(|m| m[2].to_string())
            .unwrap_or_default();
        let label = format!("  {key:<32}");
        match found(key) {
            Some((_, path)) => style(&format!("{label}✓  {path}"), "82"),
            None if !default.is_empty() => style(
                &format!("{label}-  kept default: {}", py::repr_str(&default)),
                "214",
            ),
            None => {
                style(&format!("{label}✗  not found"), "196");
                missing += 1;
            }
        }
    }
    let n_found = results.iter().filter(|(_, f)| f.is_some()).count();
    let n_default = vars.len() as i64 - n_found as i64 - missing;
    info(&format!(
        "\n  {n_found} from SSM · {n_default} defaults · {missing} missing\n"
    ));

    let lines: Vec<String> = entries
        .iter()
        .map(|(key, raw)| match key.as_deref().and_then(found) {
            Some((value, _)) => format!(
                "{}={}",
                key.as_deref().unwrap_or_default(),
                quote_value(value)
            ),
            None => raw.clone(),
        })
        .collect();
    let content = lines.join("\n") + "\n";

    if dry_run {
        info("── dry-run ─────────────────────────────────────────");
        print(&format!("{content}\n"));
        return 0;
    }
    if !yes && !gum::confirm(&format!("Write {} vars to {output}?", vars.len()), &[]) {
        eprintln!("Aborted!");
        return 1;
    }
    if let Err(e) = fs::write(&output, content) {
        return fail(&format!("{output}: {e}"));
    }
    style(&format!("Written → {output}"), "82");
    0
}

fn opt_or(value: &str, default: &str) -> String {
    if value.is_empty() { default } else { value }.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssm_paths_try_env_then_bare() {
        assert_eq!(candidates("K", "dev", "/app/"), ["/app/dev/K", "/app/K"]);
        assert_eq!(candidates("K", "", ""), ["/K"]);
    }

    #[test]
    fn quotes_only_when_a_shell_would_misread() {
        assert_eq!(quote_value("plain-1.2"), "plain-1.2");
        assert_eq!(quote_value(""), "");
        assert_eq!(quote_value("a b"), "\"a b\"");
        assert_eq!(quote_value("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(quote_value("x#y"), "\"x#y\"");
    }

    #[test]
    fn template_lines_keep_order_and_comments() {
        let e = parse_entries("# c\nA=1\n\nB=\nbad line\n");
        let keys: Vec<Option<&str>> = e.iter().map(|(k, _)| k.as_deref()).collect();
        assert_eq!(keys, [None, Some("A"), None, Some("B"), None]);
    }
}
