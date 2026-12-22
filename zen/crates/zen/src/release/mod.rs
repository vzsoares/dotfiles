const TOOLS: &[(&str, &str, &str)] = &[
    ("git", "--version", "https://git-scm.com/downloads"),
    (
        "gum",
        "--version",
        "mise use -g gum   (or: go install github.com/charmbracelet/gum@latest)",
    ),
    (
        "gitleaks",
        "version",
        "mise use -g gitleaks   (or: go install github.com/gitleaks/gitleaks/v8@latest)",
    ),
    (
        "gh",
        "--version",
        "https://cli.github.com/   (then: gh auth login)",
    ),
    (
        "git-cliff",
        "--version",
        "uv tool install git-cliff   (or: cargo install git-cliff)",
    ),
    (
        "semantic-release",
        "--version",
        "go install github.com/go-semantic-release/semantic-release/v2@latest",
    ),
    ("pre-commit", "--version", "uv tool install pre-commit"),
    (
        "lefthook",
        "version",
        "mise use -g lefthook   (or: go install github.com/evilmartians/lefthook@latest)",
    ),
];
mod phases;
mod version;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zen_core::{args, paths};
use zen_git::*;

const OPTIONAL: [&str; 5] = [
    "hooks",
    "secret_scan",
    "changelog",
    "publish",
    "github_release",
];
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn config_path() -> PathBuf {
    paths::config_home().join("zen-release/config.json")
}
fn setup() -> Result<()> {
    if paths::which("gum").is_none() {
        println!(
            "Error: gum is required (it drives the UI). Install it first:\n  {}",
            TOOLS[1].2
        );
        return Err(Error(1, String::new()));
    }
    banner("zen-release setup", "212");
    let mut tools = json!({});
    let mut required = vec![];
    let mut optional = vec![];
    for &(name, flag, hint) in TOOLS {
        let path = paths::which(name);
        let probe = path
            .as_ref()
            .and_then(|p| {
                zen_am::run(Command::new(p).arg(flag), Some(Duration::from_secs(10))).ok()
            })
            .filter(|r| r.code == 0);
        let version = probe
            .as_ref()
            .map(|r| {
                if r.stdout.is_empty() {
                    &r.stderr
                } else {
                    &r.stdout
                }
            })
            .and_then(|s| s.trim().lines().next())
            .unwrap_or_default();
        tools[name] =
            json!({"enabled":probe.is_some(),"path":path.unwrap_or_default(),"version":version});
        if probe.is_some() {
            good(&format!("  ✓ {name:<18} {version}"));
        } else if matches!(name, "git" | "gum") {
            fail(&format!("  ✗ {name:<18} not found (required)"));
            required.push((name, hint));
        } else {
            warn(&format!("  ✗ {name:<18} not found"));
            optional.push((name, hint));
        }
    }
    if !required.is_empty() {
        fail("\nSetup failed — required tools are missing. No config was saved:");
        for (name, hint) in required {
            info(&format!("  {name}: {hint}"));
        }
        info("\nInstall them and re-run `setup`.");
        return Err(Error(1, String::new()));
    }
    save(
        &config_path(),
        &json!({"schema":1,"created_at":now(),"tools":tools}),
    )?;
    good(&format!("\nSaved config to {}", config_path().display()));
    if !optional.is_empty() {
        info("\nOptional tools missing (their phases will be skipped). To enable:");
        for (name, hint) in optional {
            info(&format!("  {name}: {hint}"));
        }
        info("\nRe-run `setup` after installing to heal the config.");
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct State {
    schema: u32,
    updated_at: f64,
    version: String,
    source_branch: String,
    target_branch: String,
    no_merge: bool,
    branches: Vec<String>,
    dev: bool,
    project_type: String,
    is_github: bool,
    publishable: bool,
    hook_manager: String,
    phases: serde_json::Map<String, Value>,
    changelog: String,
    published: String,
    github_release_url: String,
    approval_id: String,
    approval_sha: String,
}
impl Default for State {
    fn default() -> Self {
        Self {
            schema: 1,
            updated_at: 0.,
            version: String::new(),
            source_branch: String::new(),
            target_branch: String::new(),
            no_merge: true,
            branches: vec![],
            dev: false,
            project_type: "generic".into(),
            is_github: false,
            publishable: false,
            hook_manager: "none".into(),
            phases: Default::default(),
            changelog: String::new(),
            published: String::new(),
            github_release_url: String::new(),
            approval_id: String::new(),
            approval_sha: String::new(),
        }
    }
}
struct Release {
    args: args::Parsed,
    dry: bool,
    yes: bool,
    dir: PathBuf,
    config: Value,
    repo: Value,
    state: State,
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
fn input(header: &str, placeholder: &str, value: &str) -> Result<String> {
    let mut a = vec!["input", "--header", header, "--placeholder", placeholder];
    if !value.is_empty() {
        a.extend(["--value", value]);
    }
    gum(&a)
}
fn ci_releases() -> Result<bool> {
    let dir = Path::new(".github/workflows");
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("yml" | "yaml")
            ) {
                let text = fs::read_to_string(path)?;
                if text.contains("gh release create") || text.contains("action-gh-release") {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
impl Release {
    fn enabled(&self, name: &str) -> bool {
        self.config["tools"][name]["enabled"] == true
    }
    fn arg(&self, k: &str) -> &str {
        self.args.value(k).unwrap_or_default()
    }
    fn confirm(&self, prompt: &str, default: bool) -> Result<bool> {
        if self.yes {
            info(&format!("[--yes] {prompt}"));
            return Ok(true);
        }
        Ok(Command::new("gum")
            .args(["confirm", &format!("--default={default}"), prompt])
            .status()?
            .success())
    }
    fn command(&self, cmd: &[&str]) -> Result<Run> {
        if self.dry {
            info(&format!("[dry-run] {}", cmd.join(" ")));
            return Ok(Run::default());
        }
        capture(".", cmd)
    }
    fn spin(&self, title: &str, cmd: &[&str]) -> Result<bool> {
        if self.dry {
            info(&format!("[dry-run] {}", cmd.join(" ")));
            return Ok(true);
        }
        Ok(Command::new("gum")
            .args(["spin", "--show-error", "--title", title, "--"])
            .args(cmd)
            .status()?
            .success())
    }
    fn save(&mut self) -> Result<()> {
        if !self.dry {
            self.state.updated_at = now();
            save(&self.dir.join("release-state.json"), &self.state)?;
        }
        Ok(())
    }
    fn phase(&mut self, name: &str, action: fn(&mut Self) -> Result<()>) -> Result<()> {
        if OPTIONAL.contains(&name) && self.repo["phases"][name] == false {
            info(&format!("{name} disabled for this repo — skipping."));
            return Ok(());
        }
        if self.state.phases.get(name).is_some_and(|v| v == "done") {
            return Ok(());
        }
        self.state.phases.insert(name.into(), json!("started"));
        self.save()?;
        let r = action(self);
        self.state.phases.insert(
            name.into(),
            json!(if r.is_ok() { "done" } else { "failed" }),
        );
        self.save()?;
        if let Err(e) = &r {
            let reason = if e.1.is_empty() { "failed" } else { "crashed" };
            fail(&format!(
                "Phase '{name}' {reason}. Fix the issue, then run:"
            ));
            info("  zen-release --resume");
        }
        r
    }
    fn detect(&mut self) -> Result<()> {
        let kind = if Path::new("go.mod").exists() {
            "go"
        } else if Path::new("pyproject.toml").exists() {
            "python"
        } else if Path::new("package.json").exists() {
            "node"
        } else {
            "generic"
        };
        self.state.project_type = kind.into();
        self.state.publishable = match kind {
            "node" => {
                let node = version::node()?;
                !string(&node["name"]).is_empty() && node["private"] != true
            }
            "python" => version::toml()?.contains_key("build-system"),
            _ => false,
        };
        self.state.is_github = git(&["remote", "get-url", "origin"])?
            .out
            .contains("github.com")
            && self.enabled("gh")
            && capture(".", &["gh", "auth", "status"])?.code == 0;
        self.state.hook_manager = if Path::new(".pre-commit-config.yaml").exists() {
            "pre-commit"
        } else if Path::new("lefthook.yml").exists() || Path::new("lefthook.yaml").exists() {
            "lefthook"
        } else if ["pre-commit", "pre-push"]
            .iter()
            .any(|n| executable(&self.dir.join("hooks").join(n)))
        {
            "native"
        } else {
            "none"
        }
        .into();
        Ok(())
    }
    fn configure(&mut self) -> Result<()> {
        let path = self.dir.join("zen-release.json");
        if !self.args.flag("--reconfigure")
            && let Some(v) = read::<Value>(&path)?
            && v.is_object()
        {
            self.repo = v;
            return Ok(());
        }
        let defaults = ["dev", "prod"].map(|name| {
            git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{name}"),
            ])
        });
        let [a, b] = defaults;
        let (mut source, mut target) = if a?.code == 0 && b?.code == 0 {
            ("dev".to_string(), "prod".to_string())
        } else {
            Default::default()
        };
        let mut phases = json!({"hooks":self.state.hook_manager!="none","secret_scan":self.enabled("gitleaks"),"changelog":true,"publish":self.state.publishable,"github_release":self.state.is_github&&!ci_releases()?});
        if self.yes {
            if !self.arg("--source").is_empty() || !self.arg("--target").is_empty() {
                source = self.arg("--source").into();
                target = self.arg("--target").into();
            }
            info("No repo config — using detection defaults (run interactively once to save).");
        } else {
            banner("First run — configure this repo", "212");
            source = input(
                "Source branch to merge FROM (empty = no merge)",
                "e.g. develop",
                &source,
            )?;
            target = input(
                if source.is_empty() {
                    "Target branch to release ON"
                } else {
                    "Target branch to release ON / merge INTO"
                },
                "e.g. master",
                &target,
            )?;
            let selected = OPTIONAL
                .into_iter()
                .filter(|k| phases[k] == true)
                .collect::<Vec<_>>()
                .join(",");
            let mut choices = vec![
                "choose",
                "--no-limit",
                "--header",
                "Enable which phases for this repo? (space toggles, enter saves)",
                "--selected",
                &selected,
            ];
            choices.extend(OPTIONAL);
            let chosen = gum(&choices)?;
            for k in OPTIONAL {
                phases[k] = json!(chosen.lines().any(|s| s == k));
            }
        }
        self.repo =
            json!({"schema":1,"branches":{"source":source,"target":target},"phases":phases});
        if !self.yes && !self.dry {
            save(&path, &self.repo)?;
            good(&format!("Saved repo config to {}", path.display()));
        }
        Ok(())
    }
    fn branches(&mut self) -> Result<()> {
        let s = &mut self.state;
        if !s.target_branch.is_empty() {
            if s.branches.is_empty() {
                if !s.no_merge && !s.source_branch.is_empty() {
                    s.branches.push(s.source_branch.clone());
                }
                s.branches.push(s.target_branch.clone());
            }
            return Ok(());
        }
        let current = checked(&["branch", "--show-current"])?;
        let branch = |key: &str, flag: &str| {
            self.args
                .value(flag)
                .filter(|x| !x.is_empty())
                .unwrap_or_else(|| string(&self.repo["branches"][key]))
                .to_string()
        };
        let source = branch("source", "--source");
        let mut target = branch("target", "--target");
        if target.is_empty() {
            target = current.clone();
        }
        let mut chain = vec![];
        if !current.is_empty() && current != target {
            chain.push(current.clone());
        }
        if !source.is_empty() && source != target && source != current {
            chain.push(source);
        }
        chain.push(target.clone());
        let local = checked(&["branch", "--format=%(refname:short)"])?;
        let missing: Vec<_> = chain
            .iter()
            .filter(|b| !local.lines().any(|l| l == *b))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(abort(&format!(
                "Branch(es) don't exist: {}. Re-run with --reconfigure.",
                missing.join(", ")
            )));
        }
        s.no_merge = chain.len() < 2;
        s.target_branch = target;
        if s.no_merge {
            info(&format!("Releasing {} (no merge)", s.target_branch));
        } else {
            s.source_branch = chain[chain.len() - 2].clone();
            info(&chain.join(" -> "));
        }
        s.branches = chain;
        Ok(())
    }
    fn approval(&mut self) -> Result<()> {
        let s = &self.state;
        let reject = |msg: &str| {
            fail(msg);
            Error(3, String::new())
        };
        let first = &s.branches[0];
        let sha = || {
            checked(&["rev-parse", &format!("refs/heads/{first}")])
                .map_err(|_| reject("Cannot resolve release SHA."))
        };
        if !s.approval_id.is_empty() {
            if !s.phases.get("merge").is_some_and(|v| v == "done") && sha()? != s.approval_sha {
                return Err(reject(&format!(
                    "{first} moved since approval {}; rerun with --restart and a new approval.",
                    s.approval_id
                )));
            }
            info(&format!("Approved by {} (resumed)", s.approval_id));
            return Ok(());
        }
        let sha = sha()?;
        if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(reject("Cannot resolve release SHA."));
        }
        let common = checked(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let repo = Path::new(&common)
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .ok_or_else(|| reject("Cannot resolve repository name."))?;
        let branch = &s.target_branch;
        let ask = format!(
            "zen-inbox ask <task> --prod release --repo {repo} --branch {branch} --sha {sha}"
        );
        let id = self.arg("--approval").to_string();
        if id.is_empty() {
            if self.dry {
                info(&format!(
                    "[dry-run] a real run needs --approval <id> from: {ask}"
                ));
                return Ok(());
            }
            if self.yes
                || env::var_os("AGENT_MANAGER_SESSION_ID").is_some_and(|v| !v.is_empty())
                || !io::stdin().is_terminal()
            {
                return Err(reject(&format!(
                    "A full release of {repo} {branch} needs an approved prod-action ask. File it, then rerun with --approval <id>:\n  {ask}"
                )));
            }
            if !self.confirm(
                &format!(
                    "Release {repo} {branch}@{} without an inbox approval?",
                    &sha[..12]
                ),
                false,
            )? {
                return Err(Error(1, "Aborted.".into()));
            }
            return Ok(());
        }
        let verb = if self.dry { "check" } else { "use" };
        let (ok, msg) = match capture(
            ".",
            &[
                "zen-inbox",
                "approval",
                verb,
                &id,
                "--action",
                "release",
                "--repo",
                repo,
                "--branch",
                branch,
                "--sha",
                &sha,
            ],
        ) {
            Err(e) => (false, format!("zen-inbox unavailable: {}", e.1)),
            Ok(r) if r.code == 0 => (true, r.out.trim().into()),
            Ok(r) if r.err.trim().is_empty() => (false, format!("zen-inbox exited {}", r.code)),
            Ok(r) => (false, r.err.trim().into()),
        };
        if self.dry {
            let display = if ok { info } else { warn };
            display(&format!("[dry-run] approval {id}: {msg}"));
            return Ok(());
        }
        if !ok {
            return Err(reject(&format!("Approval refused: {msg}")));
        }
        self.state.approval_id = id.clone();
        self.state.approval_sha = sha;
        self.save()?;
        good(&format!("Approval {id}: {msg}"));
        Ok(())
    }
    fn start(mut self) -> Result<()> {
        if self.args.flag("--dev") {
            let current = checked(&["branch", "--show-current"])?;
            if current.is_empty() {
                return Err(abort("Refusing a dev release on detached HEAD."));
            }
            if matches!(current.as_str(), "prod" | "main" | "master")
                || current == target(&self.dir)?
            {
                return Err(abort(&format!(
                    "Refusing a dev release on '{current}': it is a prod branch. Run a full release once the user approves it."
                )));
            }
            self.state.dev = true;
            self.state.target_branch = current.clone();
            info(&format!("Branch: {current}"));
            self.decide()?;
            self.write_version()?;
            self.tag()?;
            self.push()?;
            banner(
                &format!("Dev release v{} complete", self.state.version),
                "82",
            );
            return Ok(());
        }
        let path = self.dir.join("release-state.json");
        let mut restart = self.args.flag("--restart");
        if !restart && let Some(existing) = read(&path)? {
            if !self.args.flag("--resume") {
                if self.yes {
                    return Err(abort(
                        "A previous release is in progress. Pass --resume or --restart.",
                    ));
                }
                match choose(
                    "A previous release is in progress.",
                    &["Resume", "Restart", "Abort"],
                )?
                .as_str()
                {
                    "Restart" => restart = true,
                    "Resume" => {}
                    _ => return Err(Error(1, "Aborted.".into())),
                }
            }
            if !restart {
                self.state = existing;
            }
        }
        if restart && !self.dry {
            clear(&path)?;
        }
        self.detect()?;
        self.configure()?;
        self.branches()?;
        self.approval()?;
        self.phase("hooks", Self::hooks)?;
        self.phase("secret_scan", Self::scan)?;
        if self.state.version.is_empty() {
            self.decide()?;
            self.save()?;
        }
        self.phase("merge", Self::merge)?;
        self.phase("write_version", Self::write_version)?;
        self.phase("changelog", Self::changelog)?;
        self.phase("tag", Self::tag)?;
        self.phase("push", Self::push)?;
        self.phase("publish", Self::publish)?;
        self.phase("github_release", Self::github)?;
        self.phase("rebase_source", Self::sync)?;
        let s = &self.state;
        let mut summary = format!("Release v{} complete", s.version);
        if !s.published.is_empty() {
            summary.push_str(&format!("\npublished: {}", s.published));
        }
        if !s.github_release_url.is_empty() {
            summary.push_str(&format!("\nrelease: {}", s.github_release_url));
        }
        let skipped = s
            .phases
            .iter()
            .filter(|(_, v)| *v != "done")
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        if !skipped.is_empty() {
            summary.push_str(&format!("\n(skipped/incomplete: {})", skipped.join(", ")));
        }
        banner(&summary, "82");
        if self.dry && !io::stdout().is_terminal() && !s.changelog.is_empty() {
            println!("{}", s.changelog);
        }
        if !self.dry {
            clear(&path)?;
        }
        Ok(())
    }
}
fn release(p: args::Parsed) -> Result<()> {
    if paths::which("gum").is_none() {
        println!("Error: gum is required. Run: zen-release setup");
        return Err(Error(1, String::new()));
    }
    let dir = git(&["rev-parse", "--git-dir"])?
        .checked()
        .map_err(|_| abort("Not a git repository."))?
        .into();
    let config = read::<Value>(&config_path())?
        .filter(Value::is_object)
        .ok_or_else(|| abort("No zen-release config found. Run `zen-release setup` first."))?;
    let dev = p.flag("--dev");
    if !checked(&["status", "--porcelain"])?.is_empty()
        && (dev || !(p.flag("--resume") || p.flag("--restart")))
    {
        return Err(abort(
            "Working directory is not clean. Commit or stash changes first.",
        ));
    }
    banner(if dev { "Dev Release" } else { "Release" }, "212");
    Release {
        yes: p.flag("--yes") || p.flag("-y"),
        dry: p.flag("--dry-run"),
        args: p,
        dir,
        config,
        repo: Value::Null,
        state: State::default(),
    }
    .start()
}
pub fn run(raw: Vec<OsString>) -> i32 {
    let values = ["--bump", "--approval", "--source", "--target"];
    match args::parse(
        &expand_short(args::text(raw), &values),
        &[
            "--help",
            "--yes",
            "-y",
            "--resume",
            "--restart",
            "--dev",
            "--dry-run",
            "--no-scan",
            "--no-changelog",
            "--amend-changelog",
            "--reconfigure",
        ],
        &values,
    ) {
        Ok(p) if p.flag("--help") => {
            println!(
                "Usage: zen-release [setup] [--dev] [-y|--yes] [--bump patch|minor|major|finalize|auto|continue] [--source BRANCH] [--target BRANCH] [--approval ID] [--resume] [--restart] [--reconfigure] [--dry-run] [--no-scan] [--no-changelog] [--amend-changelog]"
            );
            0
        }
        Ok(p) if p.pos == ["setup"] => finish(setup()),
        Ok(p) if p.pos.is_empty() => finish(release(p)),
        other => {
            let error = match other {
                Err(e) => e,
                Ok(p) => format!("unexpected argument {}", p.pos[0]),
            };
            eprintln!("Error: {error}");
            eprintln!("Try 'zen-release --help' for help.");
            2
        }
    }
}
