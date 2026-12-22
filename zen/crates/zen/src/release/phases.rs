use super::*;
use regex::Regex;

fn resolve(text: &str, lock: bool) -> Option<String> {
    let version=Regex::new(r#"^\s*(?:"version"\s*:\s*"[^"]*",?|(?:version|(?:VERSION|VERSAO|__version__)(?:\s*:\s*\w+)?)\s*=\s*"[^"]*")\s*$"#).unwrap();
    let name = Regex::new(r#"^\s*"name"\s*:\s*"[^"]*",?\s*$"#).unwrap();
    enum Section {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    use Section::*;
    let mut section = Outside;
    let mut out = String::new();
    let mut found = false;
    for line in text.split_inclusive('\n') {
        match section {
            Outside if line.starts_with("<<<<<<< ") => section = Ours,
            Ours if line.starts_with("||||||| ") => section = Base,
            Ours | Base if line.trim_end_matches('\n') == "=======" => section = Theirs,
            Theirs if line.starts_with(">>>>>>> ") => {
                section = Outside;
                found = true;
            }
            Outside => out.push_str(line),
            Base => {}
            Ours | Theirs => {
                if !(line.trim().is_empty()
                    || version.is_match(line)
                    || lock && name.is_match(line))
                {
                    return None;
                }
                if matches!(section, Theirs) {
                    out.push_str(line);
                }
            }
        }
    }
    (found && matches!(section, Outside)).then_some(out)
}
fn conflicts() -> Result<Vec<String>> {
    Ok(checked(&["diff", "--name-only", "--diff-filter=U", "-z"])?
        .split_terminator('\0')
        .map(String::from)
        .collect())
}
fn settle(files: &[String]) -> Result<bool> {
    if files.is_empty() {
        return Ok(false);
    }
    let mut fixed = vec![];
    for file in files {
        let path = Path::new(file);
        if path.is_symlink() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(path)
            && let Some(result) = resolve(&text, path.ends_with("package-lock.json"))
        {
            fs::write(path, result)?;
            fixed.push(file.as_str());
        }
    }
    if !fixed.is_empty() {
        let mut add = vec!["--literal-pathspecs", "add", "--"];
        add.extend(&fixed);
        checked(&add)?;
        info(&format!(
            "Version-only conflicts settled: {}",
            fixed.join(", ")
        ));
    }
    Ok(fixed.len() == files.len() && git(&["commit", "--no-edit"])?.code == 0)
}
fn render(v: &str, subjects: &str) -> String {
    let headings = [
        ("feat", "Features"),
        ("fix", "Bug Fixes"),
        ("docs", "Documentation"),
        ("perf", "Performance"),
        ("refactor", "Refactor"),
        ("chore", "Chores"),
        ("other", "Other"),
    ];
    let mut groups = vec![Vec::new(); headings.len()];
    let re = Regex::new(r"^(\w+)(?:\([^)]*\))?!?:\s*(.*)$").unwrap();
    for line in subjects.lines().filter(|s| !s.trim().is_empty()) {
        let (i, text) = if let Some(m) = re.captures(line) {
            (
                headings.iter().position(|(k, _)| *k == &m[1]).unwrap_or(6),
                m[2].to_string(),
            )
        } else {
            (6, line.into())
        };
        groups[i].push(text);
    }
    let mut out = format!("## v{v}");
    for ((_, label), items) in headings.into_iter().zip(groups) {
        if !items.is_empty() {
            out.push_str(&format!("\n\n### {label}\n- {}", items.join("\n- ")));
        }
    }
    out
}
impl Release {
    pub(super) fn hooks(&mut self) -> Result<()> {
        let execute = |label: &str, cmd: &[&str]| -> Result<()> {
            let r = self.command(cmd)?;
            if r.code != 0 {
                fail(&format!("{label} failed — aborting release."));
                for s in [r.out, r.err] {
                    if !s.is_empty() {
                        println!("{s}");
                    }
                }
                return Err(Error(1, String::new()));
            }
            good(&format!("{label} passed"));
            Ok(())
        };
        match self.state.hook_manager.as_str() {
            "pre-commit" if !self.enabled("pre-commit") => {
                warn("pre-commit hooks configured but tool not enabled (run setup) — skipping.")
            }
            "pre-commit" => {
                execute(
                    "pre-commit (pre-commit stage)",
                    &["pre-commit", "run", "--all-files"],
                )?;
                execute(
                    "pre-commit (pre-push stage)",
                    &[
                        "pre-commit",
                        "run",
                        "--all-files",
                        "--hook-stage",
                        "pre-push",
                    ],
                )?;
            }
            "lefthook" if !self.enabled("lefthook") => {
                warn("lefthook configured but tool not enabled (run setup) — skipping.")
            }
            "lefthook" => {
                for n in ["pre-commit", "pre-push"] {
                    execute(&format!("lefthook {n}"), &["lefthook", "run", n])?;
                }
            }
            "native" => {
                for n in ["pre-commit", "pre-push"] {
                    let path = self.dir.join("hooks").join(n);
                    if executable(&path) {
                        execute(&format!("native {n}"), &[&path.to_string_lossy()])?;
                    }
                }
            }
            _ => info("No hooks configured — skipping hook gates."),
        }
        Ok(())
    }
    pub(super) fn scan(&mut self) -> Result<()> {
        if self.args.flag("--no-scan") {
            info("Secret scan skipped (--no-scan).");
            return Ok(());
        }
        if !self.enabled("gitleaks") {
            info("gitleaks not enabled (run setup) — skipping secret scan.");
            return Ok(());
        }
        let remote = git(&["rev-parse", &format!("origin/{}", self.state.target_branch)])?;
        let range = if remote.code == 0 {
            format!("{}..HEAD", remote.out.trim())
        } else {
            "HEAD".into()
        };
        if self.spin(
            "Scanning for secrets...",
            &[
                "gitleaks",
                "detect",
                &format!("--log-opts={range}"),
                "--redact",
                "--no-banner",
            ],
        )? {
            good("Secret scan clean");
        } else {
            fail("gitleaks found potential secrets.");
            if self.yes {
                return Err(abort("Secrets detected — aborting (headless)."));
            }
            if !self.confirm("Secrets detected. Continue anyway?", true)? {
                return Err(Error(1, String::new()));
            }
        }
        Ok(())
    }
    fn no_rebase(&self) -> Result<()> {
        if ["rebase-merge", "rebase-apply"]
            .iter()
            .any(|d| self.dir.join(d).exists())
        {
            fail("A git rebase is in progress in this repo.");
            info("  Finish it (git rebase --continue) or drop it (git rebase --abort),");
            info("  then re-run with --resume.");
            return Err(Error(1, String::new()));
        }
        Ok(())
    }
    pub(super) fn require_target(&self) -> Result<()> {
        self.no_rebase()?;
        let target = &self.state.target_branch;
        if !self.dry {
            let current = git(&["symbolic-ref", "--short", "-q", "HEAD"])?.out;
            let on = if current.trim().is_empty() {
                "detached"
            } else {
                current.trim()
            };
            if on != target {
                fail(&format!("Expected to be on {target}, but HEAD is {on}."));
                info(&format!(
                    "  git checkout {target}, then re-run with --resume."
                ));
                return Err(Error(1, String::new()));
            }
        }
        Ok(())
    }
    fn checkout(&self, branch: &str) -> Result<()> {
        if !self.spin(
            &format!("Switching to {branch}..."),
            &["git", "checkout", branch],
        )? {
            return Err(abort(&format!("Could not check out {branch}.")));
        }
        Ok(())
    }
    pub(super) fn merge(&mut self) -> Result<()> {
        let branches = &self.state.branches;
        if branches.len() < 2 {
            return Ok(());
        }
        self.no_rebase()?;
        let mut remaining = branches.as_slice();
        if self.dir.join("MERGE_HEAD").exists() {
            let files = conflicts()?;
            if self.dry {
                info("[dry-run] would finish the in-progress merge.");
                return Ok(());
            }
            let current = checked(&["branch", "--show-current"])?;
            let leg = branches
                .windows(2)
                .position(|pair| pair[1] == current)
                .ok_or_else(|| abort("The in-progress merge is outside the release chain."))?;
            if checked(&["rev-parse", "MERGE_HEAD"])?
                != checked(&["rev-parse", &format!("refs/heads/{}", branches[leg])])?
            {
                return Err(abort(
                    "The in-progress merge does not match the release source.",
                ));
            }
            remaining = &branches[leg + 1..];
            if !files.is_empty() && !settle(&files)? {
                fail(&format!(
                    "Merge in progress with unresolved conflicts: {}",
                    conflicts()?.join(", ")
                ));
                return Err(abort(
                    "Resolve and `git add` them, then re-run with --resume.",
                ));
            }
            if files.is_empty() && git(&["commit", "--no-edit"])?.code != 0 {
                return Err(abort("Could not commit the in-progress merge."));
            }
            info("Finished the in-progress merge.");
        }
        for pair in remaining.windows(2) {
            let (from, into) = (&pair[0], &pair[1]);
            self.checkout(into)?;
            self.spin(
                &format!("Pulling {into}..."),
                &["git", "pull", "--no-rebase", "--ff-only", "origin", into],
            )?;
            let v = &self.state.version;
            let msg = if into == &self.state.target_branch {
                format!("Release version {v}")
            } else {
                format!("Merge {from} into {into} for release {v}")
            };
            if !self.spin(
                &format!("Merging {from} into {into}..."),
                &["git", "merge", from, "--no-ff", "-m", &msg],
            )? {
                if settle(&conflicts()?)? {
                    info(&format!(
                        "Merged {from} into {into} (version-only conflicts auto-resolved)."
                    ));
                    continue;
                }
                fail(&format!(
                    "Merge failed. Unresolved: {}",
                    conflicts()?.join(", ")
                ));
                return Err(abort(
                    "Resolve and `git add` them, then re-run with --resume.",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn changelog(&mut self) -> Result<()> {
        if self.args.flag("--no-changelog") {
            info("Changelog skipped (--no-changelog).");
            return Ok(());
        }
        let v = &self.state.version;
        let previous = git(&["describe", "--tags", "--abbrev=0"])?.out;
        let mut section = String::new();
        if self.enabled("git-cliff") {
            section = self
                .command(&[
                    "git-cliff",
                    "--unreleased",
                    "--tag",
                    &format!("v{v}"),
                    "--strip",
                    "all",
                ])?
                .out
                .trim()
                .into();
        }
        if section.is_empty() {
            let range = if previous.trim().is_empty() {
                "HEAD".into()
            } else {
                format!("{}..HEAD", previous.trim())
            };
            section = render(v, &checked(&["log", &range, "--pretty=%s"])?);
        }
        self.state.changelog = section.clone();
        if self.dry {
            info("[dry-run] would write CHANGELOG.md section:");
            if io::stdout().is_terminal() {
                println!("{section}");
            }
            return Ok(());
        }
        let path = Path::new("CHANGELOG.md");
        let old = if path.exists() {
            fs::read_to_string(path)?
        } else {
            String::new()
        };
        fs::write(
            path,
            if old.is_empty() {
                section + "\n"
            } else {
                section + "\n\n" + &old
            },
        )?;
        if !self.yes && self.confirm("Edit CHANGELOG.md before committing?", false)? {
            Command::new(env::var_os("EDITOR").unwrap_or_else(|| "nvim".into()))
                .arg(path)
                .status()?;
            self.state.changelog = fs::read_to_string(path)?
                .split("\n\n")
                .next()
                .unwrap_or_default()
                .into();
        }
        checked(&["add", "CHANGELOG.md"])?;
        if self.args.flag("--amend-changelog")
            && checked(&["log", "-1", "--pretty=%s"])? == format!("chore: bump version to {v}")
        {
            checked(&["commit", "--amend", "--no-edit"])?;
            info("Amended changelog into the version-bump commit.");
        } else {
            checked(&["commit", "-m", &format!("docs: changelog for v{v}")])?;
        }
        Ok(())
    }
    pub(super) fn tag(&mut self) -> Result<()> {
        self.require_target()?;
        let tag = format!("v{}", self.state.version);
        if !checked(&["tag", "--list", &tag])?.is_empty() {
            if checked(&["rev-list", "-n", "1", &tag])? == checked(&["rev-parse", "HEAD"])? {
                info(&format!("Tag {tag} already at HEAD — continuing."));
                return Ok(());
            }
            return Err(abort(&format!(
                "Tag {tag} exists but not at HEAD. Resolve manually."
            )));
        }
        if self.dry {
            info(&format!("[dry-run] git tag -a {tag}"));
            return Ok(());
        }
        let s = &self.state;
        let message = if !s.changelog.is_empty() {
            s.changelog.clone()
        } else if s.dev {
            format!("Dev release {tag}")
        } else {
            format!("Release {tag}")
        };
        checked(&["tag", "-a", &tag, "-m", &message])?;
        good(&format!("Tagged {tag} on {}", s.target_branch));
        Ok(())
    }
    pub(super) fn push(&mut self) -> Result<()> {
        self.no_rebase()?;
        let target = &self.state.target_branch;
        if !self.confirm(&format!("Push {target} and tags to origin?"), true)? {
            info("Skipped push. Don't forget to push later.");
            return Ok(());
        }
        let cmd = ["git", "push", "origin", target, "--follow-tags"];
        let ok = if self.state.dev {
            self.spin(&format!("Pushing {target}..."), &cmd)?
        } else {
            info(&format!(
                "Pushing {target} (pre-push hook output follows)..."
            ));
            if self.dry {
                info(&format!("[dry-run] {}", cmd.join(" ")));
                true
            } else {
                Command::new("git").args(&cmd[1..]).status()?.success()
            }
        };
        if !ok {
            fail("Push failed. Resolve the issue, then rerun zen-release --resume");
            info(&format!(
                "  or push it yourself: git push origin {target} --follow-tags"
            ));
            if !self.state.approval_id.is_empty() {
                info("  The approval's one push may be spent; a retry may need a --prod push ask.");
            }
            return Err(Error(1, String::new()));
        }
        good(&format!("Pushed {target}"));
        Ok(())
    }
    pub(super) fn publish(&mut self) -> Result<()> {
        if !self.state.publishable {
            info("Not publishable — skipping publish.");
            return Ok(());
        }
        let v = &self.state.version;
        let name = version::name()?;
        let node = self.state.project_type == "node";
        let already = if name.is_empty() {
            false
        } else if node {
            let r = capture(".", &["npm", "view", &format!("{name}@{v}"), "version"])?;
            r.code == 0 && !r.out.trim().is_empty()
        } else {
            capture(
                ".",
                &[
                    "curl",
                    "-fsSL",
                    "--max-time",
                    "5",
                    "-o",
                    "/dev/null",
                    "-w",
                    "%{http_code}",
                    &format!("https://pypi.org/pypi/{name}/{v}/json"),
                ],
            )
            .is_ok_and(|r| r.code == 0 && r.out == "200")
        };
        if already {
            info(&format!("v{v} already on the registry — skipping publish."));
            return Ok(());
        }
        if node {
            if self.confirm("npm publish?", true)?
                && self.spin("npm publish...", &["npm", "publish"])?
            {
                self.state.published = format!("npm: {name}@{v}");
            }
        } else if self.confirm("uv build && uv publish?", true)?
            && self.spin("uv build...", &["uv", "build"])?
            && self.spin("uv publish...", &["uv", "publish"])?
        {
            self.state.published = format!("pypi: {name} {v}");
        }
        Ok(())
    }
    pub(super) fn github(&mut self) -> Result<()> {
        if !self.state.is_github {
            info("Not a GitHub repo (or gh not authenticated) — skipping GitHub release.");
            return Ok(());
        }
        let tag = format!("v{}", self.state.version);
        let view = capture(".", &["gh", "release", "view", &tag])?;
        if view.code == 0 {
            info(&format!("GitHub release {tag} already exists — skipping."));
            self.state.github_release_url = view
                .out
                .lines()
                .find_map(|s| s.strip_prefix("url\t"))
                .unwrap_or_default()
                .into();
            return Ok(());
        }
        if !self.confirm(&format!("Create GitHub release {tag}?"), true)? {
            return Ok(());
        }
        let mut args = vec!["gh", "release", "create", &tag, "--title", &tag];
        if self.state.changelog.is_empty() {
            args.push("--notes-from-tag");
        } else {
            args.extend(["--notes", &self.state.changelog]);
        }
        info(&format!("Creating GitHub release {tag}..."));
        let r = self.command(&args)?;
        if r.code != 0 {
            fail("GitHub release failed — create it manually if needed.");
            return Ok(());
        }
        self.state.github_release_url = r.out.trim().into();
        good(&format!("Created GitHub release {tag}"));
        Ok(())
    }
    pub(super) fn sync(&mut self) -> Result<()> {
        if self.state.no_merge {
            return Ok(());
        }
        self.no_rebase()?;
        let (source, target) = (&self.state.source_branch, &self.state.target_branch);
        if !self.confirm(
            &format!("Switch back to {source} and rebase with {target}?"),
            true,
        )? {
            info(&format!("Stayed on {target}. Rebase manually when ready."));
            return Ok(());
        }
        self.checkout(source)?;
        if !self.spin(
            &format!("Rebasing {source} with {target}..."),
            &["git", "rebase", target],
        )? {
            return Err(abort(
                "Rebase failed (conflicts?). Resolve, then re-run with --resume.",
            ));
        }
        if self.confirm(&format!("Push {source} to origin?"), true)? {
            if !self.spin(
                &format!("Pushing {source}..."),
                &["git", "push", "origin", source],
            )? {
                fail("Push failed. Push manually:");
                info(&format!("  git push origin {source}"));
                return Err(Error(1, String::new()));
            }
            good(&format!("Pushed {source}"));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hunks() {
        let text = "<<<<<<< HEAD\nversion = \"1\"\n||||||| base\nignored\n=======\nversion = \"2\"\n>>>>>>> next\n";
        assert_eq!(resolve(text, false).unwrap(), "version = \"2\"\n");
        assert!(resolve(&text.replace("version", "dep"), false).is_none());
        assert!(resolve(&text.replace(">>>>>>>", ""), false).is_none());
    }
    #[test]
    fn groups() {
        assert_eq!(
            render("1", "fix(core)!: bug\nfeat: new\nother"),
            "## v1\n\n### Features\n- new\n\n### Bug Fixes\n- bug\n\n### Other\n- other"
        );
    }
}
