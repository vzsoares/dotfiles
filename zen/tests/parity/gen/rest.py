"""Writes the parity cases of zen-cava, zen-cockpit, zen-pgp, zen-ytdl, zen-env,
zen-doc and zen-wrapup into zen/tests/parity/cases (stdlib only).

    python3 zen/tests/parity/gen/rest.py
    cd zen && cargo test --test parity -- --record cava- cockpit- pgp- ytdl- env- doc- wrapup-

zen-env's AWS paths have no case: the old tool reads SSM through boto3, which a
stub on PATH cannot answer; crates/zen/tests/env_ssm.rs covers them.
"""
import json
import pathlib

CASES = pathlib.Path(__file__).resolve().parents[1] / "cases"
PREFIXES = ("cava", "cockpit", "pgp", "ytdl", "env", "doc", "wrapup")
for old in CASES.glob("*.json"):
    if old.name.split("-")[0] in PREFIXES:
        old.unlink()


def case(prefix, name, args, stdin=None, files=None, stubs=None, env=None, cwd=None,
         real=None, hide=None, compare=None):
    c = {"tool": f"zen-{prefix}", "args": args}
    for key, val in (("stdin", stdin), ("files", files), ("stubs", stubs), ("env", env),
                     ("cwd", cwd), ("real", real), ("hide", hide), ("compare", compare)):
        if val is not None:
            c[key] = val
    path = CASES / f"{prefix}-{name}.json"
    assert not path.exists(), path
    path.write_text(json.dumps(c, indent=1) + "\n")


NONEMPTY = {"stderr": "nonempty"}
LOGGED = {"stdout": "ignore", "stderr": "nonempty"}

# ---- zen-cava ----
PRESETS = {f"repo/cava/presets/{n}": f"[general]\n; {n}\n" for n in ("rounded", "bars", "mono")}
PRESETS["repo/cava/presets/sub/nested"] = "x\n"
CAVA = {"cava": [{"match": ""}]}
case("cava", "list", ["--list"], files=PRESETS)
case("cava", "list-short", ["-l"], files=PRESETS)
# BSD sed keeps the "# " the script strips with GNU sed: the help text is not pinned on macOS.
case("cava", "help", ["--help"], files=PRESETS, compare={"stdout": "ignore"})
case("cava", "help-short", ["-h", "ignored"], files=PRESETS, compare={"stdout": "ignore"})
case("cava", "no-presets-dir", ["--list"])
case("cava", "run-named", ["rounded"], files=PRESETS, stubs=CAVA)
case("cava", "run-named-extra-args", ["mono", "more"], files=PRESETS, stubs=CAVA)
case("cava", "unknown-preset", ["nope"], files=PRESETS, stubs=CAVA)
case("cava", "preset-is-a-directory", ["sub"], files=PRESETS, stubs=CAVA)
case("cava", "dash-option-is-a-name", ["-x"], files=PRESETS, stubs=CAVA)
case("cava", "no-arg-no-gum", [], files=PRESETS, stubs=CAVA)
case("cava", "pick", [], files=PRESETS, stubs={**CAVA, "gum": [
    {"match": "choose", "stdout": "mono\n", "stdin": True}]})
case("cava", "pick-cancelled", [], files=PRESETS, stubs={**CAVA, "gum": [
    {"match": "choose", "exit": 130, "stdin": True}]})
case("cava", "pick-empty", [], files=PRESETS, stubs={**CAVA, "gum": [
    {"match": "choose", "stdout": "", "stdin": True}]})
case("cava", "empty-arg-picks", [""], files=PRESETS, stubs={**CAVA, "gum": [
    {"match": "choose", "stdout": "bars\n", "stdin": True}]})
case("cava", "cava-missing", ["rounded"], files=PRESETS, compare=NONEMPTY)

# ---- zen-cockpit ----
SSH = {"SSH_CONNECTION": "10.0.0.2 5000 10.0.0.1 22"}
INBOX = {"zen-inbox": [{"match": ""}]}
case("cockpit", "not-ssh", [], stubs=INBOX)
case("cockpit", "empty-ssh", [], stubs=INBOX, env={"SSH_CONNECTION": ""})
case("cockpit", "ssh", [], stubs=INBOX, env=SSH)
case("cockpit", "args-ignored", ["x", "--y"], stubs=INBOX, env=SSH)
case("cockpit", "inbox-exit-code", [], env=SSH, stubs={"zen-inbox": [{"match": "", "exit": 7}]})
case("cockpit", "inbox-missing", [], env=SSH, compare=NONEMPTY)

# ---- zen-pgp ----
def gpg(**kw):
    return [{"match": "", "stdin": True, **kw}]


def gum_rules(*extra):
    return list(extra)


MENU = {"match": "choose --header zen-pgp", "stdout": "Encrypt\n"}
MODE_PW = {"match": "Encryption mode", "stdout": "Password (symmetric)\n"}
MODE_KEY = {"match": "Encryption mode", "stdout": "Recipient key (asymmetric)\n"}
PASS = {"match": "--placeholder Encryption passphrase", "stdout": "s3cret\n"}
PASS2 = {"match": "--placeholder Confirm passphrase", "stdout": "s3cret\n"}
ALGO = {"match": "Cipher algorithm", "stdout": "AES256\n"}
WHO = {"match": "--placeholder Recipient", "stdout": "me@x.y\n"}
DOC = {"home/doc.txt": "plain\n"}
ENC = {"home/a.txt.gpg": "x", "home/b.asc": "x", "home/c.bin": "x", "home/.gpg": "x"}
OUT_DEFAULT = {"match": "--placeholder Output path", "stdout": "\n"}
DEC_PW = {"match": "Decryption mode", "stdout": "Password (symmetric)\n"}
DEC_KEY = {"match": "Decryption mode", "stdout": "Private key\n"}
DEC_PASS = {"match": "--placeholder Passphrase", "stdout": "pw\n"}
P = "pgp"
case(P, "no-gum", ["encrypt", "doc.txt"], stubs={"gpg": gpg()}, cwd="home", files=DOC,
     compare=NONEMPTY)
case(P, "no-gpg", ["encrypt", "doc.txt"], stubs={"gum": []}, cwd="home", files=DOC,
     compare=NONEMPTY)
case(P, "unknown-action", ["frobnicate"], stubs={"gum": [], "gpg": gpg()})
case(P, "menu-encrypt", [], cwd="home", files=DOC, stubs={"gum": [
    MENU, {"match": "File to encrypt", "stdout": "doc.txt\n"}, MODE_PW, PASS, PASS2, ALGO],
    "gpg": gpg()})
case(P, "menu-decrypt-lowercased", [], cwd="home", files=ENC, stubs={"gum": [
    {"match": "choose --header zen-pgp", "stdout": "Decrypt\n"},
    {"match": "File to decrypt", "stdout": "a.txt.gpg\n"}, OUT_DEFAULT, DEC_KEY],
    "gpg": gpg()})
case(P, "menu-aborted", [], stubs={"gum": [{"match": "choose", "exit": 1}], "gpg": gpg()})
case(P, "encrypt-symmetric", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_PW, PASS, PASS2, ALGO], "gpg": gpg()})
case(P, "encrypt-alias-e", ["e", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_PW, PASS, PASS2, ALGO], "gpg": gpg()})
case(P, "encrypt-dotted-name", ["enc", "./sub//a.tar.gz"], cwd="home",
     files={"home/sub/a.tar.gz": "x"}, stubs={
         "gum": [MODE_PW, PASS, PASS2, {"match": "Cipher", "stdout": "CAMELLIA256\n"}],
         "gpg": gpg()})
case(P, "encrypt-key", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_KEY, WHO], "gpg": gpg()})
case(P, "encrypt-key-no-recipient", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_KEY, {"match": "--placeholder Recipient", "stdout": "\n"}], "gpg": gpg()})
case(P, "encrypt-empty-passphrase", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_PW, {"match": "Encryption passphrase", "stdout": "\n"}], "gpg": gpg()})
case(P, "encrypt-mismatch", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_PW, PASS, {"match": "Confirm passphrase", "stdout": "other\n"}],
    "gpg": gpg()})
case(P, "encrypt-gpg-fails", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_KEY, WHO], "gpg": gpg(exit=2)})
case(P, "encrypt-aborted-mode", ["encrypt", "doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [{"match": "Encryption mode", "exit": 1}], "gpg": gpg()})
case(P, "encrypt-picks-file", ["encrypt"], cwd="home", files=DOC, stubs={
    "gum": [{"match": "file --header", "stdout": "doc.txt\n"}, MODE_KEY, WHO],
    "gpg": gpg()})
case(P, "encrypt-picker-empty-types-path", ["encrypt"], cwd="home", files=DOC, stubs={
    "gum": [{"match": "file --header", "stdout": "\n"},
            {"match": "--placeholder Path to file", "stdout": "doc.txt\n"}, MODE_KEY, WHO],
    "gpg": gpg()})
case(P, "encrypt-no-file-selected", ["encrypt"], cwd="home", stubs={
    "gum": [{"match": "file --header", "stdout": "\n"},
            {"match": "Path to file", "stdout": "\n"}], "gpg": gpg()})
case(P, "encrypt-picked-not-a-file", ["encrypt"], cwd="home", stubs={
    "gum": [{"match": "file --header", "stdout": "ghost.txt\n"}], "gpg": gpg()})
case(P, "encrypt-picker-cancelled", ["encrypt"], cwd="home", stubs={
    "gum": [{"match": "file --header", "exit": 1}], "gpg": gpg()})
case(P, "decrypt-key-default-out", ["decrypt", "a.txt.gpg"], cwd="home", files=ENC, stubs={
    "gum": [OUT_DEFAULT, DEC_KEY], "gpg": gpg()})
case(P, "decrypt-password", ["dec", "a.txt.gpg"], cwd="home", files=ENC, stubs={
    "gum": [OUT_DEFAULT, DEC_PW, DEC_PASS], "gpg": gpg()})
case(P, "decrypt-asc", ["d", "b.asc"], cwd="home", files=ENC, stubs={
    "gum": [OUT_DEFAULT, DEC_KEY], "gpg": gpg()})
case(P, "decrypt-other-suffix", ["decrypt", "c.bin"], cwd="home", files=ENC, stubs={
    "gum": [OUT_DEFAULT, DEC_KEY], "gpg": gpg()})
case(P, "decrypt-bare-suffix-name", ["decrypt", ".gpg"], cwd="home", files=ENC, stubs={
    "gum": [OUT_DEFAULT, DEC_KEY], "gpg": gpg()})
case(P, "decrypt-custom-out", ["decrypt", "a.txt.gpg"], cwd="home", files=ENC, stubs={
    "gum": [{"match": "--placeholder Output path", "stdout": "$TMP/home/out.txt\n"},
            DEC_KEY], "gpg": gpg()})
case(P, "decrypt-exists-declined", ["decrypt", "a.txt.gpg"], cwd="home",
     files={**ENC, "home/a.txt": "old"}, stubs={
         "gum": [OUT_DEFAULT, {"match": "confirm", "exit": 1}, DEC_KEY], "gpg": gpg()})
case(P, "decrypt-exists-confirmed", ["decrypt", "a.txt.gpg"], cwd="home",
     files={**ENC, "home/a.txt": "old"}, stubs={
         "gum": [OUT_DEFAULT, {"match": "confirm"}, DEC_KEY], "gpg": gpg()})
case(P, "decrypt-gpg-fails", ["decrypt", "a.txt.gpg"], cwd="home", files=ENC, stubs={
    "gum": [OUT_DEFAULT, DEC_KEY], "gpg": gpg(exit=2)})
case(P, "decrypt-picks-file", ["decrypt"], cwd="home", files=ENC, stubs={
    "gum": [{"match": "file --header", "stdout": "a.txt.gpg\n"}, OUT_DEFAULT, DEC_KEY],
    "gpg": gpg()})
case(P, "decrypt-missing-target-reaches-gpg", ["decrypt", "ghost.gpg"], cwd="home", stubs={
    "gum": [OUT_DEFAULT, DEC_KEY], "gpg": gpg(exit=2)})
case(P, "tilde-target", ["encrypt", "~/doc.txt"], cwd="home", files=DOC, stubs={
    "gum": [MODE_KEY, WHO], "gpg": gpg()})

# ---- zen-ytdl ----
LOG = "$TMP/calls.log"
LOGGER = ("{ printf '%s' \"$0\" | sed 's|.*/||'; for a in \"$@\"; do printf ' [%s]' \"$a\"; done;"
          f" printf '\\n'; }} >>{LOG}\n")
YTDLP = ("#!/bin/bash\n" + LOGGER.replace("sed 's|.*/||'", "sed 's|.*/||'") +
         '[ -n "$STUB_FAIL" ] && exit 1\n'
         'pf=""; while [ $# -gt 0 ]; do [ "$1" = after_move:filepath ] && pf=$2; shift; done\n'
         '[ -n "$STUB_NOPATH" ] && exit 0\n'
         'd=$(dirname "$pf"); f="$d/Some Title.${STUB_EXT:-webm}"\n'
         'echo raw >"$f"; printf "%s\\n" "$f" >"$pf"\n')
FFPROBE = "#!/bin/bash\n" + LOGGER + 'printf "%s" "$STUB_HEIGHT"\n'
FFMPEG = ("#!/bin/bash\n" + LOGGER + '[ -n "$STUB_FFMPEG_FAIL" ] && exit 1\n'
          'echo encoded >"${@: -1}"\n')
TOOLS = {"stubs/yt-dlp": YTDLP, "stubs/ffprobe": FFPROBE, "stubs/ffmpeg": FFMPEG}
GUM = {"gum": []}
URL = "https://example.com/watch?v=1"
Y = "ytdl"
case(Y, "no-tools", [URL, "-y"], compare={"stdout": "exact"})
case(Y, "no-gum", [URL, "-y"], files=TOOLS)
case(Y, "no-url", ["-y"], files=TOOLS, stubs=GUM)
case(Y, "video-default", [URL, "-o", "$TMP/home/out"], files=TOOLS, stubs=GUM,
     env={"STUB_HEIGHT": "480"})
case(Y, "video-default-output-is-cwd", [URL], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_HEIGHT": "480"})
case(Y, "video-high-profile", [URL, "-r", "1080", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "1080"})
case(Y, "video-720-is-baseline", [URL, "--resolution", "720", "-o", "out"], files=TOOLS,
     stubs=GUM, cwd="home", env={"STUB_HEIGHT": "720"})
case(Y, "video-best", [URL, "-r", "best", "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_HEIGHT": "2160"})
case(Y, "video-probe-empty", [URL, "-o", "out"], files=TOOLS, stubs=GUM, cwd="home")
case(Y, "video-probe-not-a-number", [URL, "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_HEIGHT": "720\n720"})
case(Y, "bad-resolution-falls-back", [URL, "-r", "999", "-o", "out"], files=TOOLS,
     stubs=GUM, cwd="home", env={"STUB_HEIGHT": "480"})
case(Y, "bad-format-is-video", [URL, "-f", "gif", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "480"})
case(Y, "format-uppercase", [URL, "-f", "VIDEO", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "480"})
case(Y, "audio", [URL, "-f", "audio", "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_EXT": "mp3"})
case(Y, "audio-m4a", [URL, "-f", "AUDIO", "-a", "m4a", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_EXT": "m4a"})
case(Y, "audio-bad-format", [URL, "-f", "audio", "-a", "wav", "-o", "out"], files=TOOLS,
     stubs=GUM, cwd="home", env={"STUB_EXT": "mp3"})
case(Y, "trim-both", [URL, "-s", "0:15", "-e", "1:30", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "480"})
case(Y, "trim-start-only", [URL, "--start", "12", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "480"})
case(Y, "trim-end-only", [URL, "--end=90", "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_HEIGHT": "480"})
case(Y, "no-fix", [URL, "--no-fix", "-o", "out"], files=TOOLS, stubs=GUM, cwd="home")
case(Y, "keep-raw", [URL, "--keep-raw", "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_HEIGHT": "480"})
case(Y, "keep-raw-mp4-source", [URL, "--keep-raw", "-o", "out"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "480", "STUB_EXT": "MP4"})
case(Y, "unique-names", [URL, "-o", "out"], stubs=GUM, cwd="home",
     files={**TOOLS, "home/out/Some Title.mp4": "a", "home/out/Some Title (1).mp4": "b"},
     env={"STUB_HEIGHT": "480"})
case(Y, "unique-raw-name", [URL, "--no-fix", "-o", "out"], stubs=GUM, cwd="home",
     files={**TOOLS, "home/out/Some Title.webm": "a"})
case(Y, "nested-output-dir", [URL, "-o", "out/a/b", "-y"], files=TOOLS, stubs=GUM,
     cwd="home", env={"STUB_HEIGHT": "480"})
case(Y, "ytdlp-fails", [URL, "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_FAIL": "1"})
case(Y, "ytdlp-reports-no-file", [URL, "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_NOPATH": "1"})
case(Y, "ffmpeg-fails", [URL, "-o", "out"], files=TOOLS, stubs=GUM, cwd="home",
     env={"STUB_HEIGHT": "480", "STUB_FFMPEG_FAIL": "1"})
case(Y, "unknown-option", [URL, "--nope"], files=TOOLS, stubs=GUM, compare=NONEMPTY)
case(Y, "extra-argument", [URL, "second"], files=TOOLS, stubs=GUM, compare=NONEMPTY)
case(Y, "option-without-value", [URL, "-r"], files=TOOLS, stubs=GUM, compare=NONEMPTY)
case(Y, "help", ["--help"], files=TOOLS, stubs=GUM, compare={"stdout": "ignore"})

# ---- zen-env: the paths that never reach AWS ----
E = "env"
GUMS = {"gum": []}
case(E, "no-gum", [], real=["which"], files={"home/.env.example": "A=1\n"}, cwd="home")
case(E, "missing-template", [], real=["which"], stubs=GUMS, cwd="home")
case(E, "missing-custom-template", ["-i", "x/./t.env"], real=["which"], stubs=GUMS, cwd="home")
case(E, "no-variables", [], real=["which"], stubs=GUMS, cwd="home",
     files={"home/.env.example": "# only a comment\n\nnot a var\n1BAD=x\n"})
case(E, "empty-template", ["--input", "e.env"], real=["which"], stubs=GUMS, cwd="home",
     files={"home/e.env": ""})
case(E, "unknown-option", ["--nope"], real=["which"], stubs=GUMS, cwd="home",
     compare=NONEMPTY)
case(E, "extra-argument", ["stray"], real=["which"], stubs=GUMS, cwd="home",
     compare=NONEMPTY)
case(E, "help", ["--help"], real=["which"], stubs=GUMS, cwd="home", compare={"stdout": "ignore"})

# ---- zen-doc ----
D = "doc"
CFG = {"home/.claude/second-brain.json": '{"vault": "$TMP/home/vault"}\n'}
CURL = ("#!/bin/bash\n" + LOGGER + '[ -n "$STUB_FAIL" ] && exit 22\n'
        'while [ $# -gt 0 ]; do case "$1" in -o) out=$2; shift 2;; *) shift;; esac; done\n'
        'echo "<html><body>Contrato</body></html>" >"$out"\nprintf "%s" "$STUB_CTYPE"\n')
UVX = ("#!/bin/bash\n" + LOGGER + '[ -n "$STUB_CONVERT_FAIL" ] && exit 3\n'
       'if [ "$1" = docling ]; then\n'
       '  while [ $# -gt 0 ]; do [ "$1" = --output ] && out=$2; shift; done\n'
       '  printf "# docling body\\n\\n| a | b |\\n" >"$out/doc.md"\n'
       'else printf "# converted body\\n\\ntext\\n"; fi\n')
QMD = [{"match": ""}]
TOOLSD = {"stubs/curl": CURL, "stubs/uvx": UVX}
STUBSD = {"qmd": QMD}
RD = ["wc"]
DC = {"dates": True}
SRC = {"home/src/page.html": "<p>hi</p>\n", "home/src/note.md": "# note\n",
       "home/src/n.txt": "plain\n", "home/src/My Doc.pdf": "%PDF\n", "home/src/noext": "x\n"}
common = dict(real=RD, cwd="home", compare=DC)
case(D, "usage", [], **common)
case(D, "help", ["--help"], **common)
case(D, "help-short", ["-h"], **common)
case(D, "unknown-command", ["frob"], compare={**DC, "stderr": "nonempty"}, real=RD)
case(D, "add-no-files", ["add"], files=CFG, stubs=STUBSD, **common)
case(D, "add-help", ["add", "-h"], files=CFG, stubs=STUBSD, **common)
case(D, "add-missing-config", ["add", "src/note.md"], files=SRC, stubs=STUBSD, **common)
case(D, "add-file-missing", ["add", "src/ghost.md"], files={**CFG, **SRC}, stubs=STUBSD, **common)
case(D, "add-markdown-copies", ["add", "src/note.md", "src/n.txt"], files={**CFG, **SRC},
     stubs=STUBSD, **common)
case(D, "add-html-converts", ["add", "src/page.html"], files={**CFG, **SRC, **TOOLSD},
     stubs=STUBSD, **common)
case(D, "add-name-with-space", ["add", "src/My Doc.pdf", "-n", "legal"],
     files={**CFG, **SRC, **TOOLSD}, stubs=STUBSD, **common)
case(D, "add-no-extension", ["add", "src/noext"], files={**CFG, **SRC, **TOOLSD},
     stubs=STUBSD, **common)
case(D, "add-docling", ["add", "src/page.html", "--docling", "--notebook", "tech"],
     files={**CFG, **SRC, **TOOLSD}, stubs=STUBSD, **common)
case(D, "add-url", ["add", "src/page.html", "--url", "https://example.com/p"],
     files={**CFG, **SRC, **TOOLSD}, stubs=STUBSD, **common)
case(D, "add-url-two-files", ["add", "src/page.html", "src/note.md", "-u", "https://x"],
     files={**CFG, **SRC, **TOOLSD}, stubs=STUBSD, **common)
case(D, "add-second-file-missing", ["add", "src/note.md", "src/ghost.md"],
     files={**CFG, **SRC}, stubs=STUBSD, **common)
case(D, "add-file-already-in-vault", ["add", "vault/raw/docs/inbox/note.md"],
     files={**CFG, "home/vault/raw/docs/inbox/note.md": "# keep me\n"}, stubs=STUBSD,
     real=RD, cwd="home", compare={**DC, "stderr": "nonempty"})
case(D, "add-dash-argument-is-a-file", ["add", "--bogus"], files={**CFG, **SRC},
     stubs=STUBSD, **common)
case(D, "add-option-without-value", ["add", "src/note.md", "-n"], files={**CFG, **SRC},
     stubs=STUBSD, compare={**DC, "stderr": "ignore"}, real=RD, cwd="home")
case(D, "add-reindex-update-fails", ["add", "src/note.md"], files={**CFG, **SRC},
     stubs={"qmd": [{"match": "update", "exit": 4}]}, **common)
case(D, "add-no-qmd", ["add", "src/note.md"], files={**CFG, **SRC}, **common)
case(D, "reindex", ["reindex"], stubs=STUBSD, **common)
case(D, "reindex-no-qmd", ["reindex"], **common)
case(D, "reindex-embed-fails", ["reindex"], stubs={"qmd": [{"match": "embed", "exit": 5}]},
     **common)
FETCH = ["fetch", "https://example.com/terms?a=1", "--name", "amazon-terms", "-n", "legal"]
case(D, "fetch-html", FETCH, files={**CFG, **TOOLSD}, stubs=STUBSD,
     env={"STUB_CTYPE": "text/html;charset=UTF-8"}, **common)
case(D, "fetch-pdf", ["fetch", "https://example.com/law.pdf", "-N", "some-law"],
     files={**CFG, **TOOLSD}, stubs=STUBSD, env={"STUB_CTYPE": "application/pdf"}, **common)
case(D, "fetch-docling", FETCH + ["-d"], files={**CFG, **TOOLSD}, stubs=STUBSD,
     env={"STUB_CTYPE": "text/html"}, **common)
case(D, "fetch-unsupported-type", FETCH, files={**CFG, **TOOLSD}, stubs=STUBSD,
     env={"STUB_CTYPE": "image/png"}, **common)
case(D, "fetch-download-fails", FETCH, files={**CFG, **TOOLSD}, stubs=STUBSD,
     env={"STUB_FAIL": "1"}, **common)
case(D, "fetch-bad-slug", ["fetch", "https://x", "--name", "Bad Name"],
     files={**CFG, **TOOLSD}, stubs=STUBSD, **common)
case(D, "fetch-no-name", ["fetch", "https://x"], files={**CFG, **TOOLSD}, stubs=STUBSD,
     **common)
case(D, "fetch-no-url", ["fetch", "--name", "x"], files={**CFG, **TOOLSD}, stubs=STUBSD,
     **common)
case(D, "fetch-help", ["fetch", "--help"], files={**CFG, **TOOLSD}, stubs=STUBSD, **common)

# ---- zen-wrapup ----
W = "wrapup"
BRAIN = {"home/.claude/second-brain.json": '{"vault": "$TMP/home/vault"}\n'}


def line(kind, content, **extra):
    return json.dumps({"type": kind, "message": {"content": content}, **extra})


def jsonl(*lines):
    return "\n".join(lines) + "\n"


TURNS = jsonl(*[line("user", f"turn {n}") for n in (1, 2, 3)])
T = "$TMP/home/t.jsonl"
CLAUDE = {"claude": [{"match": ""}]}
RW = ["nohup"]
hook_common = dict(cwd="repo")


def payload(**kw):
    return json.dumps({"transcript_path": T, "cwd": "$TMP/repo", **kw})


case(W, "usage", [])
case(W, "usage-help", ["--help"])
case(W, "usage-short-help", ["-h"])
case(W, "usage-unknown", ["frob"])
case(W, "run-no-args", ["run"])
case(W, "digest-no-args", ["digest"])
case(W, "digest-empty-arg", ["digest", ""])
case(W, "hook-recursion-guard", ["hook"], stdin=payload(), files={"home/t.jsonl": TURNS},
     env={"ZEN_WRAPUP": "1"}, **hook_common)
case(W, "hook-clear-with-marker", ["hook"], stdin=payload(reason="clear"),
     files={"home/t.jsonl": TURNS, "home/.cache/zen/rotate/clearing-s1": ""},
     env={"AGENT_MANAGER_SESSION_ID": "s1"}, stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-too-few-turns", ["hook"], stdin=payload(),
     files={"home/t.jsonl": jsonl(line("user", "one"), line("user", "two"))}, stubs=CLAUDE,
     real=RW, **hook_common)
case(W, "hook-meta-and-reminder-turns-count-once", ["hook"], stdin=payload(),
     files={"home/t.jsonl": jsonl(line("user", "a"), line("user", "b", isMeta=True),
                                  line("assistant", "x"), line("user", "c", isMeta=True))},
     stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-tool-result-only-turns-do-not-count", ["hook"], stdin=payload(),
     files={"home/t.jsonl": jsonl(*[line("user", [{"type": "tool_result", "content": "x"}])
                                    for _ in range(4)])}, stubs=CLAUDE, real=RW,
     **hook_common)
case(W, "hook-null-content-skips-the-session", ["hook"], stdin=payload(),
     files={"home/t.jsonl": TURNS + json.dumps({"type": "user", "message": {}}) + "\n"},
     stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-bad-transcript-line-skips", ["hook"], stdin=payload(),
     files={"home/t.jsonl": TURNS + "{oops\n"}, stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-min-turns-env-not-a-number", ["hook"], stdin=payload(),
     files={"home/t.jsonl": TURNS}, env={"ZEN_WRAPUP_MIN_TURNS": "many"}, stubs=CLAUDE,
     real=RW, **hook_common)
case(W, "hook-min-turns-from-config", ["hook"], stdin=payload(),
     files={"home/t.jsonl": TURNS, "repo/zen.json": '{"wrapup": {"minUserTurns": 9}}\n'},
     env={"ZEN_WRAPUP_MIN_TURNS": ""}, stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-transcript-missing", ["hook"], stdin=payload(), stubs=CLAUDE, real=RW,
     **hook_common)
case(W, "hook-no-transcript-path", ["hook"], stdin='{"cwd": "/x"}', stubs=CLAUDE, real=RW,
     **hook_common)
case(W, "hook-empty-stdin", ["hook"], stdin="", stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-null-payload", ["hook"], stdin="null", stubs=CLAUDE, real=RW, **hook_common)
case(W, "hook-malformed-stdin", ["hook"], stdin="{nope", stubs=CLAUDE, real=RW,
     compare=NONEMPTY, **hook_common)
case(W, "hook-array-stdin", ["hook"], stdin="[1]", stubs=CLAUDE, real=RW, compare=NONEMPTY,
     **hook_common)
case(W, "hook-starts-the-run", ["hook"], stdin=payload(), files={"home/t.jsonl": TURNS},
     stubs=CLAUDE, real=RW, compare={"files": "ignore", "calls": "ignore"}, **hook_common)
case(W, "hook-clear-without-marker-starts-the-run", ["hook"], stdin=payload(reason="clear"),
     files={"home/t.jsonl": TURNS}, env={"AGENT_MANAGER_SESSION_ID": "s1"}, stubs=CLAUDE,
     real=RW, compare={"files": "ignore", "calls": "ignore"}, **hook_common)
case(W, "run-no-transcript", ["run", T], files=BRAIN, stubs=CLAUDE, **hook_common)
case(W, "run-no-config", ["run", T], files={"home/t.jsonl": TURNS}, stubs=CLAUDE,
     **hook_common)
case(W, "run-no-claude", ["run", T], files={**BRAIN, "home/t.jsonl": TURNS}, **hook_common)
case(W, "run", ["run", T, "$TMP/repo"], files={**BRAIN, "home/t.jsonl": TURNS}, stubs=CLAUDE,
     **hook_common)
case(W, "run-cwd-defaults-to-pwd", ["run", T], files={**BRAIN, "home/t.jsonl": TURNS},
     stubs=CLAUDE, **hook_common)
case(W, "run-model-from-env", ["run", T, "$TMP/repo"], files={**BRAIN, "home/t.jsonl": TURNS},
     stubs=CLAUDE, env={"ZEN_WRAPUP_MODEL": "opus"}, **hook_common)
case(W, "run-model-from-config", ["run", T, "$TMP/repo"],
     files={**BRAIN, "home/t.jsonl": TURNS, "repo/zen.json": '{"wrapup": {"model": "haiku"}}\n'},
     stubs=CLAUDE, **hook_common)
case(W, "run-claude-exit-code", ["run", T, "$TMP/repo"],
     files={**BRAIN, "home/t.jsonl": TURNS}, stubs={"claude": [{"match": "", "exit": 3}]},
     **hook_common)
case(W, "run-session-id-drops-jsonl", ["run", "$TMP/home/dir/abc-123.jsonl", "$TMP/repo"],
     files={**BRAIN, "home/dir/abc-123.jsonl": TURNS}, stubs=CLAUDE, **hook_common)
case(W, "run-bad-transcript-stops-before-claude", ["run", T, "$TMP/repo"],
     files={**BRAIN, "home/t.jsonl": "{oops\n"}, stubs=CLAUDE, compare=NONEMPTY,
     **hook_common)
case(W, "run-cwd-missing", ["run", T, "$TMP/ghost"], files={**BRAIN, "home/t.jsonl": TURNS},
     stubs=CLAUDE, compare=NONEMPTY, **hook_common)


def digest(name, text, **kw):
    case(W, f"digest-{name}", ["digest", T], files={"home/t.jsonl": text}, **kw)


digest("plain", jsonl(line("user", "hello there"), line("assistant", "hi"),
                      line("summary", "ignored"), line("user", "bye", isMeta=True)))
digest("blocks", jsonl(
    line("user", [{"type": "text", "text": "  padded \n"}, {"type": "image"}]),
    line("assistant", [
        {"type": "thinking", "thinking": "hmm"},
        {"type": "text", "text": "answer"},
        {"type": "tool_use", "name": "Bash", "input": {"command": "ls -la\nsecond", "description": ""}},
        {"type": "tool_use", "name": "Read", "input": {"file_path": "/a/b"}},
        {"type": "tool_use", "name": "Skill", "input": {"skill": "wrapup"}},
        {"type": "tool_use", "name": "Grep", "input": {"query": "needle", "description": False}},
        {"type": "tool_use", "name": "Task", "input": {"description": "do x", "command": "no"}},
        {"type": "tool_use", "name": "Odd", "input": {}},
        {"type": "tool_use", "name": "Obj", "input": {"command": {"a": [1, "b"]}}},
        {"type": "tool_use", "name": "Num", "input": {"file_path": 7}},
        {"type": "tool_use", "input": {"query": "unnamed"}},
        {"type": "tool_use", "name": "NoInput"}]),
    line("user", [{"type": "tool_result", "is_error": True, "content": "boom\nline two"},
                  {"type": "tool_result", "is_error": False, "content": "fine"},
                  {"type": "tool_result", "content": "unflagged"},
                  {"type": "tool_result", "is_error": True,
                   "content": [{"type": "text", "text": "part one"}, {"type": "image"},
                               {"text": 5}, {"text": None}, "str", {"text": True}]}])))
digest("system-reminders", jsonl(
    line("user", "<system-reminder>\nrules\nmore\n</system-reminder>\nreal question"),
    line("user", "<system-reminder>only</system-reminder>"),
    line("user", [{"type": "text", "text": "a<system-reminder>x</system-reminder>b<system-reminder>y</system-reminder>c"}]),
    line("user", "<system-reminder>unclosed")))
digest("clipping", jsonl(
    line("user", "é" * 2000), line("user", "é" * 2001),
    line("assistant", [{"type": "tool_use", "name": "T", "input": {"command": "x" * 160}},
                       {"type": "tool_use", "name": "T", "input": {"command": "x" * 161}}]),
    line("user", [{"type": "tool_result", "is_error": True, "content": "y" * 300},
                  {"type": "tool_result", "is_error": True, "content": "y" * 301}])))
digest("empty-file", "")
digest("blank-lines", "\n\n" + line("user", "x") + "\n\n\n" + line("assistant", "y") + "\n")
digest("two-values-on-a-line", line("user", "a") + " " + line("assistant", "b") + "\n")
digest("no-trailing-newline", line("user", "a"))
digest("malformed-line-stops", line("user", "kept") + "\n{oops\n" + line("user", "lost") + "\n",
       compare=NONEMPTY)
digest("null-content-stops", line("user", "kept") + "\n" + json.dumps({"type": "user"}) + "\n"
       + line("user", "lost") + "\n", compare=NONEMPTY)
digest("scalar-line-stops", line("user", "kept") + "\n5\n" + line("user", "lost") + "\n",
       compare=NONEMPTY)
digest("null-line-skipped", line("user", "a") + "\nnull\n" + line("user", "b") + "\n")
digest("text-block-without-text-stops", jsonl(
    line("user", "kept"), line("user", [{"type": "text"}]), line("user", "lost")),
    compare=NONEMPTY)
digest("message-not-an-object-stops", jsonl(
    line("user", "kept"), json.dumps({"type": "user", "message": "str"}), line("user", "lost")),
    compare=NONEMPTY)
digest("tool-error-without-content-stops", jsonl(
    line("assistant", "kept"),
    line("user", [{"type": "tool_result", "is_error": True}]), line("user", "lost")),
    compare=NONEMPTY)
digest("string-block-stops", jsonl(
    line("assistant", "kept"), line("user", ["bare string"]), line("user", "lost")),
    compare=NONEMPTY)
digest("null-block-skipped", jsonl(line("user", [None, {"type": "text", "text": "ok"}])))
digest("object-content", jsonl(line("user", {"a": {"type": "text", "text": "in object"}})))
digest("string-input-stops", jsonl(
    line("assistant", "kept"), line("assistant", [{"type": "tool_use", "name": "X", "input": "str"}]),
    line("user", "lost")), compare=NONEMPTY)
case(W, "digest-missing-file", ["digest", "$TMP/home/ghost.jsonl"], compare=NONEMPTY)
