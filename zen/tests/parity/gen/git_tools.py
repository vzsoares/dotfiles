# /// script
# requires-python = ">=3.11"
# dependencies = ["typer>=0.12", "tomlkit>=0.13"]
# ///
"""Record with --record, compare with /absolute/path/to/zen."""

import difflib
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPTS = HERE.parents[3] / "scripts"
FAKE = r"""
import json, os, sys
from pathlib import Path
tool = Path(sys.argv[0]).name
args = sys.argv[1:]
case = os.environ["CASE"]
if tool == "board.py":
    tool = "zen-board"
with open(os.environ["LOG"], "a") as log:
    if tool == "claude":
        args.append(sys.stdin.read())
    if tool != "gum" or args[0] != "style":
        print(json.dumps([tool, *args]), file=log)
if tool == "gum":
    if args[0] == "style":
        print(args[-1])
    elif args[0] == "spin":
        cmd = args[args.index("--")+1:]
        os.execvp(cmd[0], cmd)
    elif args[0] == "--version":
        print("gum 1")
elif tool == "claude":
    print({"bad":"Please run /login","empty":"<empty/>"}.get(case,"ignored\n```\n<msg>\nfeat: generated\n</msg>\n```"))
elif tool == "agent-manager" and args[0] == "sessions":
    print(json.dumps([dict(name="worker",id="sid",directory=os.environ["WT"],branch="work")]))
elif tool == "zen-board":
    if args[0] == "project": print('{"project":"fixture"}')
    if args[0] == "add": print('{"proposal":4}')
if (tool,case) in [("gitleaks","scan"), ("zen-release","relfail"), ("zen-board","boardfail"), ("zen-inbox","refused"), ("npm","publishfail") ] or (case=="justfail" and args==["merge-gate"]):
    print("refused", file=sys.stderr)
    sys.exit(1)
if case=="broken" and args==["--version"] and tool=="gum":sys.exit(1)
if case=="scanblock" and tool=="gitleaks":sys.exit(1)
if case=="published" and tool=="npm" and args[0]=="view":
    print("1.2.4")
    sys.exit(0)
if tool=="semantic-release" and args==["--dry","--no-ci"]:print("next 2.0.0")
if tool=="gh" and args[:2]==["release","view"]:sys.exit(1)
if tool=="gh" and args[:2]==["release","create"]:print("https://example.invalid/fixture")
if tool=="zen-inbox": print("approved")
if tool=="npm" and args[0]=="view": sys.exit(1)
"""
CASES = {
    "commit": "clean unstaged staged explicit plain encrypted secret scan force bad empty hook generated combined attached acceptcluster dashvalue",
    "merge": "unknown dirty diverged gate justfail relfail boardfail protected dry master main partial self absent followup database symlink shared override phase retry_release retry_board retry_cleanup retry_rebase force_branch unsafe_branch",
    "release": "setup missing config dirty dev master main prod saved node python flutter go bad bump missingbranch dry denied refused full chain amend publishfail conflict versionconflict rebase optional broken github published auto scanblock configure repeatyes",
}


def executable(file, text):
    file.write_text(text)
    file.chmod(0o755)


def fixture(tmp, tool, case, binary):
    repo, wt, remote, bin = [tmp / x for x in ("repo", "worker", "origin.git", "bin")]
    bin.mkdir()
    repo.mkdir()
    log = tmp / "calls"
    log.touch()
    env = {
        "HOME": str(tmp),
        "XDG_STATE_HOME": str(tmp),
        "XDG_CONFIG_HOME": str(tmp),
        "XDG_CACHE_HOME": str(tmp),
        "ZEN_FLOW_DB": str(tmp / "db"),
        "GIT_CONFIG_NOSYSTEM": "1",
        "GIT_ALLOW_PROTOCOL": "file",
        "PATH": f"{bin}:/usr/bin:/bin",
        "CASE": case,
        "WT": str(wt),
        "LOG": str(log),
        "LANG": "C",
        "LC_ALL": "C",
        "PYTHONUTF8": "1",
        "GIT_AUTHOR_DATE": "2024-01-02T00:00:00Z",
        "GIT_COMMITTER_DATE": "2024-01-02T00:00:00Z",
        "ZEN_COMMIT_MODEL": "fixture",
        "AGENT_MANAGER_SESSION_ID": "sid" if case == "self" else "caller",
    }
    for name in [
        "gum",
        "gitleaks",
        "ggshield",
        "claude",
        "zen-inbox",
        "zen-board",
        "board.py",
        "agent-manager",
        "zen-release",
        "just",
        "gh",
        "npm",
        "uv",
        "curl",
        "git-cliff",
        "semantic-release",
        "pre-commit",
        "lefthook",
    ]:
        executable(bin / name, f"#!{sys.executable}\n" + FAKE)
    if case == "missing":
        (bin / "gum").unlink()

    if case == "optional":
        for name in (
            "gh",
            "git-cliff",
            "semantic-release",
            "pre-commit",
            "lefthook",
            "gitleaks",
        ):
            (bin / name).unlink()
    if case == "github":
        remote = tmp / "github.com.git"

    def git(*args, cwd=repo):
        return (
            subprocess.run(
                ["git", *args], cwd=cwd, env=env, check=True, capture_output=True
            )
            .stdout.decode()
            .strip()
        )

    def commit(path, msg="feat: base"):
        git("add", "-A", cwd=path)
        git("commit", "-qm", msg, cwd=path)

    def put(name, content, cwd=repo):
        p = cwd / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(content if isinstance(content, bytes) else content.encode())

    branch = case if case in ("master", "main", "prod") else "dev"
    git("init", "-q", "-b", branch)
    git("config", "user.email", "test@example.invalid")
    git("config", "user.name", "Tester")
    git("init", "--bare", "-q", str(remote))
    git("remote", "add", "origin", str(remote))
    put("readme", "base\n")
    if case in (
        "node",
        "published",
        "full",
        "amend",
        "publishfail",
        "versionconflict",
        "chain",
    ):
        put(
            "package.json",
            '{"name":"fixture","version": "1.2.3","private": '
            + ("false" if case in ("publishfail", "published") else "true")
            + "}\n",
        )
        put(
            "package-lock.json",
            '{"version": "1.2.3","packages":{"":{"version": "1.2.3"},"dep":{"version": "3.0.0"}}}\n',
        )
    if case == "versionconflict":
        put("package.json", '{\n  "version": "1.2.1"\n}\n')
    if case == "python":
        put(
            "pyproject.toml",
            '[project]\nversion  = "1.2.3" # keep\n[tool.dep]\nversion = "9"\n',
        )
        put("src/config.py", 'VERSION: str = "1.2.3"\n')
    if case == "flutter":
        put("app/pubspec.yaml", "version: 1.2.3-dev.2+42 # store\n")
    if case == "go":
        put("go.mod", "module fixture\n")
    if tool == "release" and case == "bad":
        put("package.json", '{"version":"oops"}')
    if case in ("database", "symlink", "shared"):
        put(".gitignore", ".env\n")
    commit(repo)
    if case in ("saved", "protected"):
        put(".git/zen-release.json", json.dumps({"branches": {"target": "dev"}}))
    if tool == "commit":
        args = ["-a", "-y"]
        if case not in ("clean",):
            put("with space", "change\n")
        if case in ("clean", "unstaged", "staged"):
            args = ["--yes"]
            if case == "staged":
                git("add", "with space")
        if case in ("explicit", "hook"):
            args = ["--all", "-m", "fix: example", "--task", "#42"]
        if case == "combined":
            args = ["-am", "fix: combined"]
        if case == "attached":
            args = ["-a", "-mfix: attached"]
        if case == "acceptcluster":
            args = ["-ay"]
        if case == "dashvalue":
            args = ["-a", "--message", "-ay"]
        if case == "hook":
            executable(
                repo / ".git/hooks/pre-commit", "#!/bin/sh\necho rejected >&2\nexit 1\n"
            )
        if case in ("plain", "encrypted"):
            put(
                ".env.gpg", b"\x8ctest" if case == "encrypted" else b"\xef\xbb\xbfplain"
            )
        if case in ("secret", "force"):
            for file in (".env", ".npmrc", "auth.json", "id_rsa", "private.pem"):
                put(file, "_authToken")
            if case == "force":
                args += ["--force", "--message", "test: override"]
        if case == "generated":
            for file in (
                "id_rsa.pub",
                "ok.pub.pem",
                ".env.example",
                "Cargo.lock",
                "art.PNG",
                "x.min.js",
            ):
                put(file, "fixture")
            put("raw", b"\xff")
            put("data", b"\0")
    elif tool == "merge":
        args = ["unknown" if case == "unknown" else "worker", "--json"]
        git("worktree", "add", "-q", "-b", "work", str(wt))
        put("feature", "ok", wt)
        if case == "gate":
            put("a.test.ts", "test." + "only('bad', () => {})\n", wt)
        if case == "followup":
            put("a.ts", "// short" + "cut: 50, increase at 51\n", wt)
        if case == "justfail":
            put("justfile", "", wt)
        commit(
            wt, "feat: feature" + ("" if case == "absent" else "\n\nTask: #MB-42-P2")
        )
        if case == "dirty":
            put("junk", "?", wt)
        if case in ("diverged", "retry_rebase"):
            put("extra", "x")
            commit(repo)
        if case in ("database", "shared", "symlink"):
            put(
                ".env",
                'export DATABASE_URL="postgres://localhost/'
                + ("shared" if case == "shared" else "core_wt_fixture")
                + '?x=1"\n',
                wt,
            )
            if case == "symlink":
                (wt / ".env").rename(tmp / "env")
                (wt / ".env").symlink_to(tmp / "env")
        if case in ("force_branch", "unsafe_branch"):
            git("branch", "upstream")
            git("branch", "--set-upstream-to=upstream", "work")
        if case == "dry":
            args += ["--dry-run"]
        if case == "partial":
            args += ["--phase", "1/2"]
        if case == "phase":
            args += ["--phase", "0/2"]
        if case == "override":
            args += ["--task", "43", "--phase", "2/2"]
    else:
        if case not in ("config", "setup", "missing"):
            put("zen-release/config.json", '{"schema":1,"tools":{}}', tmp)
        args = ["--yes", "--bump", "patch"]
        if case in ("setup", "missing", "optional", "broken"):
            args = ["setup"]
        elif case in (
            "dev",
            "master",
            "main",
            "prod",
            "saved",
            "node",
            "python",
            "flutter",
            "go",
            "bad",
            "bump",
            "rebase",
        ):
            args += ["--dev"]
            if case == "bump":
                args = ["--dev", "-y"]
            if case == "rebase":
                (repo / ".git/rebase-merge").mkdir()
        else:
            if case != "denied":
                args += ["--approval", "test"]
            if case == "github":
                put("zen-release/config.json", '{"tools":{"gh":{"enabled":true}}}', tmp)
            if case == "scanblock":
                put(
                    "zen-release/config.json",
                    '{"tools":{"gitleaks":{"enabled":true}}}',
                    tmp,
                )
            if case == "auto":
                args[2] = "auto"
            if case == "configure":
                args = [
                    "--reconfigure",
                    "--bump",
                    "minor",
                    "--approval",
                    "test",
                    "--source",
                    "dev",
                    "--target",
                    "dev",
                ]
            if case == "repeatyes":
                args[0] = "-yy"
            if case == "missingbranch":
                args += ["--target", "absent"]
            if case == "dirty":
                put("junk", "?")
            if case == "amend":
                args += ["--amend-changelog"]
            if case == "dry":
                args += ["--dry-run"]
            if case in ("full", "chain", "conflict", "versionconflict", "dry"):
                git("branch", "prod")
                if case == "chain":
                    git("checkout", "-qb", "feature")
                if case in ("conflict", "versionconflict"):
                    for ref, number in [("prod", "2"), ("dev", "3")]:
                        git("checkout", "-q", ref)
                        put(
                            "readme" if case == "conflict" else "package.json",
                            number
                            if case == "conflict"
                            else '{\n  "version": "1.2.' + number + '"\n}\n',
                        )
                        commit(repo)
    if binary:
        link = bin / ("zen-" + tool)
        link.unlink(missing_ok=True)
        link.symlink_to(binary)
        cmd = [link]
    else:
        for file in (tool + ".py", "gate.py", "lib/sessions.py"):
            (bin / file).parent.mkdir(exist_ok=True)
            shutil.copy(SCRIPTS / file, bin / file)
        cmd = [sys.executable, bin / (tool + ".py")]
    retry = {
        "retry_release": ("relfail", 5),
        "retry_board": ("boardfail", 7),
        "retry_cleanup": ("relfail", 5),
        "retry_rebase": ("diverged", 3),
        "unsafe_branch": ("relfail", 5),
    }
    if case in retry:
        fail, code = retry[case]
        first = subprocess.run(
            [*cmd, *args],
            cwd=repo,
            env={**env, "CASE": fail},
            stdin=subprocess.DEVNULL,
            capture_output=True,
            check=False,
        )
        assert first.returncode == code, first.stderr
        if case == "retry_cleanup":
            git("worktree", "remove", str(wt))
            git("branch", "-d", "work")
        if case == "unsafe_branch":
            put("more", "more", wt)
            commit(wt)
        if case == "retry_rebase":
            git("rebase", "dev", cwd=wt)
            git("merge", "--ff-only", "work")
    r = subprocess.run(
        [*cmd, *args],
        check=False,
        cwd=repo,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
    )
    files = {}
    for path in [
        repo / ".git/release-state.json",
        tmp / "zen-merge/worker.json",
        tmp / "zen-release/config.json",
        repo / ".git/zen-release.json",
    ]:
        if path.exists():
            data = json.loads(path.read_text())
            for key in ("updated_at", "created_at"):
                if key in data:
                    data[key] = 0
            files[path.name] = data
    result = {
        "code": r.returncode,
        "out": json.loads(r.stdout) if tool == "merge" else r.stdout,
        "err": r.stderr,
        "calls": [json.loads(line) for line in log.read_text().splitlines()],
        "files": files,
        "local": git("show-ref"),
        "remote": git("for-each-ref", cwd=remote),
        "head": git("log", "-1", "--format=%B"),
        "status": git("status", "--porcelain"),
        "worker": wt.exists(),
    }
    if tool == "release":
        result["contents"] = {
            p.relative_to(repo).as_posix(): p.read_text()
            for p in repo.rglob("*")
            if p.is_file() and ".git" not in p.parts
        }
    # Temp roots, board executable location, installed Git version and calendar date vary.
    text = (
        json.dumps(result, indent=2, ensure_ascii=False, sort_keys=True)
        .replace(str(tmp), "$TMP")
        .replace("$TMP/bin/board.py", "zen-board")
    )
    text = re.sub(r'git version [^"\\]+', "git version X", text)
    return re.sub(r"20\d\d-\d\d-\d\d", "DATE", text) + "\n"


if __name__ == "__main__":
    record = sys.argv[1] == "--record"
    failed = []
    for tool, cases in CASES.items():
        if (
            sys.argv[2:]
            and tool not in sys.argv[2:]
            and not set(cases.split()).intersection(sys.argv[2:])
        ):
            continue
        for case in cases.split():
            if sys.argv[2:] and not {case, tool}.intersection(sys.argv[2:]):
                continue
            with tempfile.TemporaryDirectory() as root:
                actual = fixture(
                    Path(root).resolve(),
                    tool,
                    case,
                    None if record else Path(sys.argv[1]).resolve(),
                )
            dest = HERE.parent / "golden" / "git" / tool / (case + ".json")
            if record:
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_text(actual)
                print(tool, case, json.loads(actual)["code"])
            elif actual != dest.read_text():
                failed.append(dest.stem)
                print(
                    tool,
                    case,
                    *difflib.unified_diff(
                        dest.read_text().splitlines(), actual.splitlines(), n=1
                    ),
                    sep="\n",
                )
    if failed:
        sys.exit(str(failed))
