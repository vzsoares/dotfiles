use super::*;
use regex::Regex;
use std::sync::LazyLock;
use toml_edit::DocumentMut;

static PUBSPEC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^version:\s*([^\s+#]+)(?:\+(\d+))?").unwrap());
pub(super) fn node() -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read("package.json")?)?)
}
pub(super) fn toml() -> Result<DocumentMut> {
    fs::read_to_string("pyproject.toml")?
        .parse::<DocumentMut>()
        .map_err(|e| Error(1, e.to_string()))
}
fn project(doc: &DocumentMut, key: &str) -> Option<String> {
    doc.get("project")?.get(key)?.as_str().map(String::from)
}
pub(super) fn name() -> Result<String> {
    if Path::new("package.json").exists()
        && let Some(n) = node()?["name"].as_str()
    {
        return Ok(n.into());
    }
    if Path::new("pyproject.toml").exists() {
        return Ok(project(&toml()?, "name").unwrap_or_default());
    }
    Ok(String::new())
}
fn pubspec() -> Result<Option<PathBuf>> {
    let root = PathBuf::from("pubspec.yaml");
    if root.exists() {
        return Ok(Some(root));
    }
    let mut found = None;
    for entry in fs::read_dir(".")? {
        let name = entry?.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = Path::new(&name).join("pubspec.yaml");
        if path.is_file() && PUBSPEC.is_match(&fs::read_to_string(&path)?) {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(path);
        }
    }
    Ok(found)
}
fn detect() -> Result<String> {
    if Path::new("pyproject.toml").exists()
        && let Some(v) = project(&toml()?, "version").filter(|s| !s.is_empty())
    {
        return Ok(v);
    }
    if Path::new("package.json").exists()
        && let Some(v) = node()?["version"].as_str().filter(|s| !s.is_empty())
    {
        return Ok(v.into());
    }
    if let Some(path) = pubspec()?
        && let Some(c) = PUBSPEC.captures(&fs::read_to_string(path)?)
    {
        return Ok(c[1].into());
    }
    Ok(checked(&["tag", "--list", "v*", "--sort=-v:refname"])?
        .lines()
        .next()
        .unwrap_or("0.0.0")
        .trim_start_matches('v')
        .into())
}
fn parse(s: &str) -> Option<(u64, u64, u64, Option<u64>)> {
    static SEMVER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d+)\.(\d+)\.(\d+)(?:-dev\.(\d+))?$").unwrap());
    let c = SEMVER.captures(s)?;
    let n = |v: &str| v.parse::<u64>().ok().filter(|x| *x < u64::MAX);
    Some((
        n(&c[1])?,
        n(&c[2])?,
        n(&c[3])?,
        if let Some(m) = c.get(4) {
            Some(n(m.as_str())?)
        } else {
            None
        },
    ))
}
fn invalid(s: &str) -> Error {
    abort(&format!(
        "Could not parse version '{s}'. Expected X.Y.Z or X.Y.Z-dev.N."
    ))
}
fn configs(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(if depth == 0 { Path::new(".") } else { dir })? {
        let e = entry?;
        let name = e.file_name();
        let s = name.to_string_lossy();
        let file = dir.join(&name);
        if s.starts_with('.') || matches!(&*s, "venv" | "node_modules" | "target" | "__pycache__") {
            continue;
        }
        if e.file_type()?.is_dir() && depth < 3 {
            configs(&file, depth + 1, files)?;
        }
        if e.file_type()?.is_file() && matches!(&*s, "config.py" | "settings.py") {
            files.push(file);
        }
    }
    Ok(())
}

// Borrow raw JSON values to edit only the root package and packages[""].
fn package(text: &str, lock: bool, v: &str) -> Result<String> {
    use serde_json::value::RawValue;
    #[derive(Deserialize)]
    struct Package<'a> {
        #[serde(borrow)]
        version: Option<&'a RawValue>,
        #[serde(borrow)]
        packages: Option<&'a RawValue>,
    }
    #[derive(Deserialize)]
    struct Packages<'a> {
        #[serde(borrow, rename = "")]
        root: Option<Root<'a>>,
    }
    #[derive(Deserialize)]
    struct Root<'a> {
        #[serde(borrow)]
        version: Option<&'a RawValue>,
    }
    let p: Package = serde_json::from_str(text)?;
    let nested = p
        .packages
        .filter(|_| lock)
        .map(|raw| serde_json::from_str::<Packages>(raw.get()))
        .transpose()?
        .and_then(|p| p.root)
        .and_then(|p| p.version);
    let mut ranges = vec![];
    for value in [p.version, nested].into_iter().flatten() {
        let raw = value.get();
        if raw.starts_with('"') {
            let at = raw.as_ptr().addr() - text.as_ptr().addr();
            ranges.push(text[..at].trim_end().len()..at + raw.len());
        }
    }
    ranges.sort_by_key(|r| std::cmp::Reverse(r.start));
    let mut result = text.to_string();
    for range in ranges {
        result.replace_range(range, &format!(" \"{v}\""));
    }
    Ok(result)
}
impl Release {
    pub(super) fn decide(&mut self) -> Result<()> {
        if !self.dry
            && git(&["remote", "get-url", "origin"])?.code == 0
            && git(&["fetch", "--tags", "--quiet", "origin"])?.code != 0
        {
            warn("Could not fetch tags from origin; using local tags.");
        }
        let current = detect()?;
        let (a, b, c, d) = parse(&current).ok_or_else(|| invalid(&current))?;
        info(&format!("Current version: {current}"));
        let dev = self.state.dev;
        let suffix = if dev { "-dev.1" } else { "" };
        let mut candidates = vec![
            ("patch", format!("{a}.{b}.{}{suffix}", c + 1)),
            ("minor", format!("{a}.{}.0{suffix}", b + 1)),
            ("major", format!("{}.0.0{suffix}", a + 1)),
        ];
        if dev && let Some(n) = d {
            candidates.push(("continue", format!("{a}.{b}.{c}-dev.{}", n + 1)));
        }
        if !dev {
            candidates.insert(0, ("finalize", format!("{a}.{b}.{c}")));
        }
        let mut bump = self.arg("--bump").to_string();
        let interactive = bump.is_empty() && !self.yes;
        if interactive {
            let mut menu: Vec<_> = candidates
                .iter()
                .filter(|(k, _)| *k != "finalize" || d.is_some())
                .map(|(k, v)| format!("{k:<9} ({v})"))
                .collect();
            if dev {
                if d.is_some() {
                    menu.rotate_right(1);
                }
                menu.push("custom".into());
            } else if self.enabled("semantic-release") {
                menu.push("auto      (semantic-release)".into());
            }
            bump = choose(
                "Version bump?",
                &menu.iter().map(String::as_str).collect::<Vec<_>>(),
            )?
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .into();
        } else if bump.is_empty() {
            if dev && d.is_some() {
                bump = "continue".into();
            } else {
                return Err(abort(
                    "Headless run can't prompt for the version bump (use --bump) — pass the matching flag.",
                ));
            }
        }
        self.state.version = if interactive && dev && bump == "custom" {
            let v = input("Custom version", "X.Y.Z-dev.N", "")?;
            parse(&v).ok_or_else(|| invalid(&v))?;
            v
        } else if !dev && bump == "auto" {
            let r = self.command(&["semantic-release", "--dry", "--no-ci"])?;
            Regex::new(r"\d+\.\d+\.\d+")
                .unwrap()
                .find(&r.out)
                .ok_or_else(|| {
                    abort("semantic-release did not produce a version — pick manually and re-run.")
                })?
                .as_str()
                .into()
        } else if let Some((_, value)) = candidates.iter().find(|(k, _)| *k == bump) {
            value.clone()
        } else {
            let mut names = candidates.iter().map(|(k, _)| *k).collect::<Vec<_>>();
            if !dev {
                names.push("auto");
            }
            return Err(abort(&format!(
                "--bump must be one of: {}",
                names.join(", ")
            )));
        };
        style(
            &format!("Releasing v{}", self.state.version),
            &["--bold", "--foreground", "212"],
        );
        Ok(())
    }
    pub(super) fn write_version(&mut self) -> Result<()> {
        self.require_target()?;
        let markers = git(&["grep", "-n", "-E", "^(<{7} |>{7} )"])?;
        if markers.code == 0 && !markers.out.trim().is_empty() {
            fail("Merge-conflict markers found in tracked files:");
            info(markers.out.trim());
            return Err(abort(
                "Fix the resolution, commit, then re-run with --resume.",
            ));
        }
        let v = &self.state.version;
        let mut updated = vec![];
        let mut update = |path: &Path, text: String| -> Result<()> {
            if !self.dry {
                fs::write(path, text)?;
            }
            updated.push(path.to_string_lossy().into_owned());
            Ok(())
        };
        for name in ["package.json", "package-lock.json"] {
            if Path::new(name).exists() {
                update(
                    Path::new(name),
                    package(&fs::read_to_string(name)?, name == "package-lock.json", v)?,
                )?;
            }
        }
        if Path::new("pyproject.toml").exists() {
            let mut doc = toml()?;
            if let Some(item) = doc
                .get_mut("project")
                .and_then(|p| p.get_mut("version"))
                .and_then(toml_edit::Item::as_value_mut)
            {
                let decor = item.decor().clone();
                *item = toml_edit::Value::from(v.as_str());
                *item.decor_mut() = decor;
                update(Path::new("pyproject.toml"), doc.to_string())?;
            }
        }
        if let Some(path) = pubspec()? {
            let text = fs::read_to_string(&path)?;
            if let Some(m) = PUBSPEC.captures(&text) {
                let mut build = m
                    .get(2)
                    .map_or("0", |s| s.as_str())
                    .parse::<u64>()
                    .map_err(|_| invalid(v))?;
                if &m[1] != v || m.get(2).is_none() {
                    build = build.checked_add(1).ok_or_else(|| invalid(v))?;
                }
                update(
                    &path,
                    PUBSPEC
                        .replace(&text, format!("version: {v}+{build}"))
                        .into_owned(),
                )?;
            }
        }
        let re =
            Regex::new(r#"(?m)^(\s*(?:VERSION|VERSAO|__version__)(?:\s*:\s*\w+)?\s*=\s*)"[^"]*""#)
                .unwrap();
        let mut paths = vec![];
        configs(Path::new(""), 0, &mut paths)?;
        paths.sort_by_key(|p| p.ends_with("settings.py"));
        for path in paths {
            let text = fs::read_to_string(&path)?;
            if re.is_match(&text) {
                update(
                    &path,
                    re.replace_all(&text, format!("${{1}}\"{v}\"")).into_owned(),
                )?;
            }
        }
        if updated.is_empty() {
            info("No version files found to update.");
            return Ok(());
        }
        info(&format!("Updated: {}", updated.join(", ")));
        if self.dry {
            return Ok(());
        }
        let subject = format!("chore: bump version to {v}");
        if checked(&["log", "-1", "--pretty=%s"])? == subject {
            info("Version bump already committed — skipping.");
            return Ok(());
        }
        let mut add = vec!["--literal-pathspecs", "add", "--"];
        add.extend(updated.iter().map(String::as_str));
        checked(&add)?;
        if git(&["diff", "--cached", "--quiet"])?.code != 0 {
            checked(&["commit", "-m", &subject])?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert_eq!(parse("0.0.0-dev.0"), Some((0, 0, 0, Some(0))));
        for bad in ["1.0", "v1.0.0", "1.0.0-dev", "1.2.3+2", "1.2.3-rc.0"] {
            assert!(parse(bad).is_none());
        }
    }
    #[test]
    fn non_lock_packages_and_missing_root() {
        let manifest = r#"{"packages":["app"],"version":"1"}"#;
        assert_eq!(
            package(manifest, false, "2").unwrap(),
            r#"{"packages":["app"],"version": "2"}"#
        );
        let lock = r#"{"version":"1","packages":{"dep":{"version":"keep"}}}"#;
        assert_eq!(
            package(lock, true, "2").unwrap(),
            r#"{"version": "2","packages":{"dep":{"version":"keep"}}}"#
        );
    }
    #[test]
    fn dependency_first() {
        let text = r#"{"packages":{"dep":{"version":"keep"},"":{"version":"1"}},"version":"1"}"#;
        assert_eq!(
            package(text, true, "2").unwrap(),
            r#"{"packages":{"dep":{"version":"keep"},"":{"version": "2"}},"version": "2"}"#
        );
    }
}
