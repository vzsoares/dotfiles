use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::os::unix::process::CommandExt;
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};
use zen_am::{agent_manager, field, find_session, is_live, list_sessions};
use zen_core::{args, paths, py};
use zen_git::*;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    session: String,
    session_id: String,
    worktree: String,
    branch: String,
    main: String,
    base: String,
    release: bool,
    task_id: String,
    tag: String,
    part: String,
    shas: Vec<String>,
    board: String,
    stopped: String,
    followups: Vec<String>,
    proposal: String,
    #[serde(default = "live")]
    worker_live: bool,
    phases: BTreeMap<String, String>,
    #[serde(skip)]
    dry: bool,
}
fn live() -> bool {
    true
}
fn phase(raw: &str) -> Result<bool> {
    if raw.is_empty() {
        return Ok(false);
    }
    if let Some((n, m)) = raw.split_once('/')
        && !raw.contains('+')
        && let (Ok(n), Ok(m)) = (n.parse::<u64>(), m.parse::<u64>())
        && n > 0
        && n <= m
    {
        return Ok(n < m);
    }
    Err(Error(
        1,
        format!(
            "bad --phase {}: want N/M with 1 <= N <= M",
            py::repr_str(raw)
        ),
    ))
}
fn normalize(raw: &str) -> (String, String) {
    let id = raw.trim().trim_start_matches('#');
    static TASK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:MB-)?(\d+)(?:-(P\d+))?$").unwrap());
    if let Some(c) = TASK.captures(id) {
        return (c[1].into(), c.get(2).map_or("", |m| m.as_str()).into());
    }
    (id.into(), String::new())
}
fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}
fn database(dir: &str) -> Option<String> {
    let file = Path::new(dir).join(".env");
    if file.is_symlink() || !file.is_file() {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    let re = Regex::new(r"(?m)^[ \t]*(?:export[ \t]+)?DATABASE_URL[ \t]*=[ \t]*(.*)$").unwrap();
    let m = re.captures(&text)?;
    let v = m[1].trim();
    let url = match v.chars().next()? {
        q @ ('\'' | '"') => v[1..].split(q).next()?,
        _ => v.split(" #").next()?.trim(),
    };
    let path = url.split(['?', '#']).next()?;
    let name = if let Some((_, host)) = path.split_once("://") {
        host.split_once('/')?.1
    } else {
        path
    }
    .trim_start_matches('/');
    name.starts_with("core_wt_").then(|| name.into())
}
impl State {
    fn git(&self, a: &[&str]) -> Result<Run> {
        git_at(&self.main, a)
    }
    fn exists(&self, b: &str) -> Result<bool> {
        Ok(self
            .git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{b}"),
            ])?
            .code
            == 0)
    }
    fn protected(&self, b: &str) -> Result<bool> {
        if b == "prod" {
            return Ok(true);
        }
        let common = self
            .git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?
            .checked()?;
        Ok(self.exists("dev")? && target(Path::new(&common))? == b)
    }
    fn mutate(&self, cwd: &str, cmd: &[&str]) -> Result<Run> {
        if self.dry {
            eprintln!(
                "[dry-run] (cd {cwd} && {})",
                cmd.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
            );
            return Ok(Run::default());
        }
        capture(cwd, cmd)
    }
    fn ancestor(&self, a: &str, b: &str) -> Result<bool> {
        Ok(self.git(&["merge-base", "--is-ancestor", a, b])?.code == 0)
    }
    fn history(&mut self, initial: bool) -> Result<()> {
        let mut range = format!("{}..{}", self.base, self.branch);
        if self.git(&["rev-list", "--count", &range])?.checked()? == "0" {
            range.clear();
            let log = self
                .git(&[
                    "log",
                    "-g",
                    "--format=%H %gs",
                    &format!("refs/heads/{}", self.base),
                ])?
                .checked()?;
            let mut entries = log.lines();
            if entries.by_ref().any(|line| {
                line.split_once(' ')
                    .is_some_and(|(_, s)| s.starts_with(&format!("merge {}:", self.branch)))
            }) && let Some((sha, _)) = entries.next().and_then(|s| s.split_once(' '))
            {
                range = format!("{sha}..{}", self.branch);
            }
        }
        if !range.is_empty() {
            if self.task_id.is_empty() {
                let log = self
                    .git(&["log", &range, "--format=%(trailers:key=Task,valueonly)"])?
                    .checked()?;
                let id = log
                    .lines()
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .unwrap_or_default()
                    .trim_start_matches('#');
                self.task_id = if initial { id.into() } else { normalize(id).0 };
            }
            self.shas = self
                .git(&["log", "--format=%h", &range])?
                .checked()?
                .split_whitespace()
                .map(String::from)
                .collect();
        } else {
            for sha in std::mem::take(&mut self.shas) {
                if self.ancestor(&sha, &self.branch)? {
                    self.shas.push(sha);
                }
            }
            if self.shas.is_empty() {
                self.shas.push(
                    self.git(&["log", "-1", "--format=%h", &self.branch])?
                        .checked()?,
                );
            }
        }
        Ok(())
    }
    fn resolve(&mut self, base: &str) -> Result<()> {
        let sessions =
            list_sessions().ok_or_else(|| Error(1, "agent-manager sessions failed".into()))?;
        let key = py::repr_str(&self.session);
        let row = find_session(&self.session, &sessions)
            .ok_or_else(|| Error(1, format!("unknown session {key}")))?;
        self.worktree = field(row, "directory").into();
        self.branch = field(row, "branch").into();
        self.session_id = field(row, "id").into();
        if self.branch.is_empty() || self.worktree.is_empty() {
            return Err(Error(1, format!("session {key} has no worktree branch")));
        }
        let list = git_at(&self.worktree, &["worktree", "list", "--porcelain"])?;
        self.main = list
            .out
            .lines()
            .find_map(|s| s.strip_prefix("worktree "))
            .ok_or_else(|| Error(1, format!("{} is not a git worktree", self.worktree)))?
            .into();
        if fs::canonicalize(&self.worktree)? == fs::canonicalize(&self.main)? {
            return Err(Error(
                1,
                format!(
                    "{} is the main checkout, not a worker worktree",
                    self.worktree
                ),
            ));
        }
        if self.protected(base)? {
            return Err(Error(
                6,
                format!("refusing to land on protected branch '{base}'"),
            ));
        }
        self.base = if self.exists(base)? {
            base.into()
        } else if base == "dev" {
            let on = self.git(&["branch", "--show-current"])?.checked()?;
            if !matches!(on.as_str(), "main" | "master") {
                return Err(Error(
                    6,
                    format!(
                        "no dev branch and the main checkout is on '{on}', not main/master; see Branch model in the zen-flow skill"
                    ),
                ));
            }
            on
        } else {
            return Err(Error(1, format!("no branch '{base}' in {}", self.main)));
        };
        self.release = self.base == "dev";
        if self.protected(&self.base)? {
            return Err(Error(
                6,
                format!("refusing to land on protected branch '{}'", self.base),
            ));
        }
        if self.branch == self.base || self.protected(&self.branch)? {
            return Err(Error(
                6,
                format!("refusing to merge branch '{}'", self.branch),
            ));
        }
        self.history(true)
    }
    fn clean(&self) -> Result<()> {
        for (label, path) in [
            ("worker worktree", &self.worktree),
            ("main checkout", &self.main),
        ] {
            if !git_at(path, &["status", "--porcelain"])?
                .checked()?
                .is_empty()
            {
                return Err(Error(4, format!("{label} {path} has uncommitted changes")));
            }
        }
        let on = self.git(&["branch", "--show-current"])?.checked()?;
        if on != self.base {
            return Err(Error(
                4,
                format!("main checkout is on '{on}', not '{}'", self.base),
            ));
        }
        Ok(())
    }
    fn gate(&mut self) -> Result<()> {
        // A concurrent link-bin may have replaced the on-disk executable.
        #[cfg(target_os = "linux")]
        let binary = Path::new("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        let binary = env::current_exe()?;
        let result = Command::new(binary)
            .arg0("zen")
            .args(["gate", "--json", "--base", &self.base])
            .current_dir(&self.worktree)
            .output()?;
        if !matches!(result.status.code(), Some(0 | 1)) {
            return Err(Error(
                1,
                String::from_utf8_lossy(&result.stderr).trim().into(),
            ));
        }
        #[derive(Deserialize)]
        struct Hit {
            file: String,
            line: u64,
            text: String,
            rule: String,
        }
        #[derive(Deserialize)]
        struct Report {
            hits: Vec<Hit>,
            followups: Vec<Hit>,
        }
        let report: Report = serde_json::from_slice(&result.stdout)?;
        self.followups.clear();
        for h in report.followups {
            eprintln!("{}:{} {} (follow-up)", h.file, h.line, h.rule);
            self.followups
                .push(format!("{}:{} {}", h.file, h.line, h.text));
        }
        if !report.hits.is_empty() || !result.status.success() {
            for h in &report.hits {
                eprintln!("{}:{} {}", h.file, h.line, h.rule);
            }
            return Err(Error(2, format!("zen-gate: {} hit(s)", report.hits.len())));
        }
        let just_error = |e: Error| Error(2, format!("just merge-gate: {}", e.1));
        if Path::new(&self.worktree).join("justfile").is_file()
            && capture(&self.worktree, &["just", "--show", "merge-gate"])
                .map_err(just_error)?
                .code
                == 0
        {
            let r = self
                .mutate(&self.worktree, &["just", "merge-gate"])
                .map_err(just_error)?;
            if r.code != 0 {
                eprint!("{}{}", r.out, r.err);
                return Err(Error(2, "just merge-gate failed".into()));
            }
        }
        Ok(())
    }
    fn merge(&mut self) -> Result<()> {
        self.history(false)?;
        if self.ancestor(&self.branch, &self.base)? {
            return Ok(());
        }
        if !self.ancestor(&self.base, &self.branch)? {
            return Err(Error(
                3,
                format!("{} is not a fast-forward of {}", self.branch, self.base),
            ));
        }
        let r = self.mutate(&self.main, &["git", "merge", "--ff-only", &self.branch])?;
        if r.code != 0 {
            return Err(Error(
                3,
                if r.err.trim().is_empty() {
                    "git merge --ff-only failed".into()
                } else {
                    r.err.trim().into()
                },
            ));
        }
        Ok(())
    }
    fn release(&mut self) -> Result<()> {
        if !self.release {
            self.tag = "push pending".into();
            return Ok(());
        }
        if self.protected(&self.base)? {
            return Err(Error(
                6,
                format!("refusing to release from '{}'", self.base),
            ));
        }
        let r = self.mutate(
            &self.main,
            &["zen-release", "--dev", "--yes", "--bump", "patch"],
        )?;
        if r.code != 0 {
            return Err(Error(5, format!("zen-release failed:\n{}", r.tail(5))));
        }
        self.tag = if self.dry {
            "(dry-run)".into()
        } else {
            self.git(&["tag", "--points-at", "HEAD", "--sort=-v:refname"])?
                .out
                .split_whitespace()
                .next()
                .unwrap_or("(untagged)")
                .into()
        };
        Ok(())
    }
    fn archive(&mut self) -> Result<()> {
        let id = &self.session_id;
        if self.dry {
            eprintln!("[dry-run] agent-manager archive {id} --json");
            return Ok(());
        }
        self.worker_live = list_sessions()
            .unwrap_or_default()
            .into_iter()
            .find(|s| field(s, "id") == id)
            .is_none_or(|mut s| {
                s.remove("archived");
                is_live(&s)
            });
        if agent_manager(&["archive", id, "--json"]).0 != 0 {
            return Err(Error(1, format!("agent-manager archive {id} failed")));
        }
        Ok(())
    }
    fn stop(&mut self) {
        let id = &self.session_id;
        self.stopped = if env::var("AGENT_MANAGER_SESSION_ID").ok().as_ref() == Some(id) {
            eprintln!("zen-merge: not stopping the calling session");
            "self"
        } else if self.dry {
            eprintln!("[dry-run] agent-manager kill {id} --json");
            "(dry-run)"
        } else if !self.worker_live {
            "already dead"
        } else if agent_manager(&["kill", id, "--json"]).0 != 0 {
            eprintln!(
                "zen-merge: agent-manager kill {id} failed; the worker process may still be running"
            );
            "failed"
        } else {
            "killed"
        }
        .into();
    }
    fn worktree(&self) -> Result<()> {
        if !Path::new(&self.worktree).exists() {
            return Ok(());
        }
        if let Some(name) = database(&self.worktree) {
            match self.mutate(&self.worktree, &["just", "wt-db", "--drop"]) {
                Err(e) => eprintln!("zen-merge: could not drop {name}: {}", e.1),
                Ok(r) if r.code != 0 => eprintln!(
                    "zen-merge: just wt-db --drop failed for {name}; drop it by hand:\n{}",
                    r.tail(3)
                ),
                _ => {}
            }
        }
        self.mutate(&self.main, &["git", "worktree", "remove", &self.worktree])?
            .checked()?;
        Ok(())
    }
    fn branch(&self) -> Result<()> {
        if !self.exists(&self.branch)?
            || self
                .mutate(&self.main, &["git", "branch", "-d", &self.branch])?
                .code
                == 0
        {
            return Ok(());
        }
        if !self.ancestor(&self.branch, &self.base)? {
            return Err(Error(
                1,
                format!(
                    "{} is not merged into {}; left in place",
                    self.branch, self.base
                ),
            ));
        }
        self.mutate(&self.main, &["git", "branch", "-D", &self.branch])?
            .checked()?;
        Ok(())
    }
    fn board(&mut self) -> Result<()> {
        if self.task_id.is_empty() {
            self.board = "skipped".into();
            return Ok(());
        }
        let mut parts = vec![];
        if !self.part.is_empty() {
            parts.push(format!("phase {}", self.part));
        }
        parts.push(self.tag.clone());
        if !self.shas.is_empty() {
            parts.push(self.shas.join(" "));
        }
        let note = parts.join(" · ");
        let partial = phase(&self.part)?;
        let verb = if partial { "note" } else { "done" };
        let mut cmd = vec!["zen-board", verb, &self.task_id];
        if !partial {
            cmd.push("--note");
        }
        cmd.push(&note);
        let r = self.mutate(&self.main, &cmd)?;
        if r.code != 0 {
            return Err(Error(7, format!("zen-board {verb} failed:\n{}", r.tail(5))));
        }
        self.board = if self.dry {
            "(dry-run)"
        } else if partial {
            "noted"
        } else {
            "done"
        }
        .into();
        Ok(())
    }
    fn propose(&mut self) -> Result<()> {
        if self.followups.is_empty() || self.task_id.is_empty() {
            return Ok(());
        }
        let id = &self.task_id;
        let data: Value = serde_json::from_str(
            &capture(&self.main, &["zen-board", "project", id, "--json"])?.checked()?,
        )?;
        let project = data["project"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Error(1, format!("task #{id} has no mapped project")))?;
        let mut why = self.followups.join("; ");
        if why.chars().count() > 300 {
            why = why.chars().take(299).collect::<String>() + "…";
        }
        let result = self
            .mutate(
                &self.main,
                &[
                    "zen-board",
                    "add",
                    &format!("Shortcuts left by #{id}: {}", self.followups.len()),
                    "--project",
                    project,
                    "--leftover",
                    "--related",
                    id,
                    "--why",
                    &why,
                    "--json",
                ],
            )?
            .checked()?;
        if !self.dry
            && let Some(n) = serde_json::from_str::<Value>(&result)?["proposal"].as_i64()
        {
            self.proposal = format!("p{n}");
        }
        Ok(())
    }
    fn done(&self, name: &str) -> bool {
        self.phases.get(name).is_some_and(|s| s == "done")
    }
    fn step(
        &mut self,
        path: &Path,
        name: &str,
        f: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if self.done(name) {
            return Ok(());
        }
        let r = f(self);
        self.phases.insert(
            name.into(),
            if r.is_ok() { "done" } else { "failed" }.into(),
        );
        if !self.dry && (r.is_ok() || name != "resolve") {
            save(path, self)?;
        }
        r
    }
}
fn land(session: &str, p: &args::Parsed) -> Result<State> {
    let part = p.value("--phase").unwrap_or_default();
    phase(part)?;
    let path = env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| paths::home().join(".local/state"))
        .join("zen-merge")
        .join(format!("{}.json", session.replace('/', "_")));
    let mut s: State = if p.flag("--restart") {
        State::default()
    } else {
        read(&path)?.unwrap_or_default()
    };
    if !s.done("archive") {
        s.worker_live = true;
    }
    s.session = session.into();
    s.dry = p.flag("--dry-run");
    if !part.is_empty() {
        s.part = part.into();
    }
    phase(&s.part)?;
    if !s.done("merge") {
        s.phases.remove("clean");
        s.phases.remove("gate");
    }
    s.step(&path, "resolve", |s| {
        s.resolve(p.value("--base").unwrap_or("dev"))
    })?;
    let (id, mut suffix) = normalize(&s.task_id);
    let (task, extra) = normalize(p.value("--task").unwrap_or_default());
    if suffix.is_empty() {
        suffix = extra;
    }
    s.task_id = id;
    if !task.is_empty() && task != s.task_id {
        if !s.task_id.is_empty() {
            eprintln!("zen-merge: --task {task} overrides Task: {}", s.task_id);
        }
        s.task_id = task;
    }
    if !suffix.is_empty() && s.part.is_empty() {
        eprintln!(
            "zen-merge: task {}-{suffix} has a phase suffix but no --phase; closing the task",
            s.task_id
        );
    }
    s.step(&path, "clean", |s| s.clean())?;
    s.step(&path, "gate", State::gate)?;
    s.step(&path, "merge", State::merge)?;
    s.step(&path, "release", State::release)?;
    s.step(&path, "archive", State::archive)?;
    s.step(&path, "stop", |s| {
        s.stop();
        Ok(())
    })?;
    s.step(&path, "worktree", |s| s.worktree())?;
    s.step(&path, "branch", |s| s.branch())?;
    s.step(&path, "board", State::board)?;
    s.step(&path, "propose", |s| {
        if let Err(e) = s.propose() {
            eprintln!("zen-merge: shortcuts not proposed: {}", e.1);
        }
        Ok(())
    })?;
    if !s.dry {
        clear(&path)?;
    }
    Ok(s)
}
pub fn run(raw: Vec<OsString>) -> i32 {
    let p = match args::parse(
        &args::text(raw),
        &["--help", "--json", "--restart", "--dry-run"],
        &["--task", "--base", "--phase"],
    ) {
        Ok(p) if p.flag("--help") => {
            println!(
                "Usage: zen-merge SESSION [--base BRANCH] [--phase N/M] [--task ID] [--restart] [--dry-run] [--json]"
            );
            return 0;
        }
        Ok(p) if p.pos.len() == 1 => p,
        _ => {
            eprintln!("Try 'zen-merge --help' for help.");
            return 2;
        }
    };
    let session = &p.pos[0];
    match land(session, &p) {
        Err(Error(code, error)) => {
            if p.flag("--json") {
                println!(
                    "{}",
                    py::dumps(
                        &json!({"session":session,"ok":false,"exit":code,"error":error}),
                        None
                    )
                );
            }
            eprintln!("zen-merge: {error}");
            if code == 1 && !p.flag("--dry-run") {
                eprintln!("  fix it, then rerun zen-merge to resume");
            }
            if code == 7 {
                eprintln!("  rerun zen-merge to retry the board step, or mark it Done via MCP");
            }
            code
        }
        Ok(s) => {
            if p.flag("--json") {
                println!(
                    "{}",
                    py::dumps(
                        &json!({"session":session,"ok":true,"task_id":s.task_id,"tag":s.tag,"base":s.base,"branch":s.branch,"cleanup":if s.dry{"dry-run"}else{"ok"},"board":s.board,"proposal":s.proposal,"stopped":s.stopped,"phase":s.part}),
                        None
                    )
                );
            } else {
                let task = if s.task_id.is_empty() {
                    "-".into()
                } else {
                    format!("#{}", s.task_id)
                };
                let end = if s.dry {
                    "dry-run, nothing changed".into()
                } else {
                    match s.board.as_str() {
                        "skipped" => "cleanup ok · board skipped".into(),
                        "noted" => format!("cleanup ok · board noted (phase {})", s.part),
                        _ => "cleanup ok".into(),
                    }
                };
                println!("{task} · {} · {end}", s.tag);
            }
            0
        }
    }
}
