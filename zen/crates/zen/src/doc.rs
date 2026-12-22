//! zen-doc: add documents to the second-brain vault as searchable Markdown
//! and refresh the qmd index (port of scripts/doc.sh). Conversion stays with
//! uvx (markitdown, docling), downloads with curl, indexing with qmd.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use zen_core::out::print;
use zen_core::paths::which;
use zen_core::time::now_local;
use zen_core::{args, vault};

const COLLECTION: &str = "valt";
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131 Safari/537.36";
const USAGE: &str = "usage: zen-doc add <file...> [--notebook NAME] [--docling] [--url URL]
       zen-doc fetch <url> --name SLUG [--notebook NAME] [--docling]
       zen-doc reindex

  add        copy files into <vault>/raw/docs/<notebook>/, convert to .md, reindex
  fetch      download a URL as <SLUG>-<YYYY-MM-DD>.<ext>, then add it with --url
  reindex    re-scan the vault and refresh embeddings (qmd update + embed)

  -n, --notebook NAME   group sources under raw/docs/NAME (default: inbox)
  -d, --docling         convert with docling (tables, multi-column, scans);
                        default is markitdown (fast)
  -u, --url URL         record the page's address as `url:` (one file only)
  -N, --name SLUG       fetch: file name stem; today's date is appended
";

/// The exit code to leave with.
type Done = Result<(), i32>;

fn die(msg: &str) -> i32 {
    eprintln!("zen-doc: {msg}");
    1
}

fn usage_err() -> i32 {
    eprint!("{USAGE}");
    1
}

fn today() -> String {
    now_local().format("%Y-%m-%d").to_string()
}

fn reindex() -> Done {
    if which("qmd").is_none() {
        return Err(die("qmd not installed (bun install -g @tobilu/qmd)"));
    }
    for args in [vec!["update"], vec!["embed", "-c", COLLECTION]] {
        let status = Command::new("qmd").args(&args).status();
        match status {
            Ok(s) if s.success() => {}
            Ok(s) => return Err(s.code().unwrap_or(1)),
            Err(e) => return Err(die(&format!("qmd: {e}"))),
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Markitdown,
    Docling,
}

impl Engine {
    fn name(self) -> &'static str {
        match self {
            Self::Markitdown => "markitdown",
            Self::Docling => "docling",
        }
    }
}

/// The converter's Markdown for `src`.
fn body(src: &Path, engine: Engine) -> Result<String, i32> {
    match engine {
        Engine::Markitdown => {
            let out = Command::new("uvx")
                .args(["--from", "markitdown[all]", "markitdown"])
                .arg(src)
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .output()
                .map_err(|e| die(&format!("uvx: {e}")))?;
            if !out.status.success() {
                return Err(out.status.code().unwrap_or(1));
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Engine::Docling => {
            let tmp = mktemp()?;
            let result = docling(src, &tmp);
            let _ = fs::remove_dir_all(&tmp);
            result
        }
    }
}

/// docling writes `<stem>.md` into --output and cannot stream to stdout.
fn docling(src: &Path, tmp: &Path) -> Result<String, i32> {
    let ran = Command::new("uvx")
        .arg("docling")
        .arg(src)
        .args(["--to", "md", "--output"])
        .arg(tmp)
        .stdout(Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| die(&format!("uvx: {e}")))?;
    if !ran.success() {
        return Err(ran.code().unwrap_or(1));
    }
    let mut files: Vec<PathBuf> = fs::read_dir(tmp)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(die("docling produced no Markdown"));
    }
    let mut text = String::new();
    for f in files {
        text += &fs::read_to_string(&f).map_err(|e| die(&format!("{}: {e}", f.display())))?;
    }
    Ok(text)
}

fn mktemp() -> Result<PathBuf, i32> {
    let out = Command::new("mktemp")
        .arg("-d")
        .output()
        .map_err(|e| die(&format!("mktemp: {e}")))?;
    if !out.status.success() {
        return Err(die("mktemp failed"));
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&out.stdout).trim_end_matches('\n'),
    ))
}

fn convert(src: &Path, out: &Path, engine: Engine, url: &str) -> Done {
    let body = body(src, engine)?;
    let name = src.file_name().unwrap_or_default().to_string_lossy();
    let url_line = if url.is_empty() {
        String::new()
    } else {
        format!("url: {url}\n")
    };
    let text = format!(
        "---\nsource: {name}\n{url_line}converter: {}\nconverted: {}\n---\n\n{body}",
        engine.name(),
        today()
    );
    fs::write(out, text).map_err(|e| die(&format!("{}: {e}", out.display())))
}

/// `${name%.*}`: the name without its last extension.
fn stem(name: &str) -> &str {
    name.rfind('.').map_or(name, |i| &name[..i])
}

fn cmd_add(args: &[String]) -> Done {
    let (mut notebook, mut engine, mut url) =
        ("inbox".to_string(), Engine::Markitdown, String::new());
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-n" | "--notebook" | "-u" | "--url" => {
                let Some(v) = it.next() else { return Err(1) };
                if a == "-n" || a == "--notebook" {
                    notebook = v.clone();
                } else {
                    url = v.clone();
                }
            }
            "-d" | "--docling" => engine = Engine::Docling,
            "-h" | "--help" => {
                print(USAGE);
                return Ok(());
            }
            _ => files.push(a.clone()),
        }
    }
    if files.is_empty() {
        return Err(usage_err());
    }
    if !url.is_empty() && files.len() != 1 {
        return Err(die("--url takes exactly one file"));
    }
    let brain = zen_core::paths::home().join(".claude/second-brain.json");
    if !brain.is_file() {
        return Err(die(&format!("missing {}", brain.display())));
    }
    let dest = vault::path()
        .map_err(|e| die(&e))?
        .join("raw/docs")
        .join(&notebook);
    fs::create_dir_all(&dest).map_err(|e| die(&format!("{}: {e}", dest.display())))?;

    for f in &files {
        if !Path::new(f).is_file() {
            return Err(die(&format!("not a file: {f}")));
        }
        let name = Path::new(f)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let copy = dest.join(&name);
        // fs::copy truncates the target first: adding a vault file to itself would empty it.
        if fs::canonicalize(f)
            .ok()
            .is_some_and(|a| Some(a) == fs::canonicalize(&copy).ok())
            || fs::copy(f, &copy).is_err()
        {
            eprintln!("cp: {f} and {} are identical or unwritable", copy.display());
            return Err(1);
        }
        if name.ends_with(".md") || name.ends_with(".txt") {
            print(&format!("copied  {notebook}/{name}\n"));
            continue;
        }
        let twin = dest.join(format!("{}.md", stem(&name)));
        convert(&copy, &twin, engine, &url)?;
        let lines = fs::read(&twin).map_or(0, |b| b.iter().filter(|&&c| c == b'\n').count());
        print(&format!(
            "converted  {notebook}/{name} -> {}.md ({lines} lines)\n",
            stem(&name)
        ));
    }
    reindex()
}

fn cmd_fetch(args: &[String]) -> Done {
    let (mut url, mut slug) = (String::new(), String::new());
    let mut pass: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-N" | "--name" | "-n" | "--notebook" => {
                let Some(v) = it.next() else { return Err(1) };
                if a == "-N" || a == "--name" {
                    slug = v.clone();
                } else {
                    pass.extend([a.clone(), v.clone()]);
                }
            }
            "-d" | "--docling" => pass.push(a.clone()),
            "-h" | "--help" => {
                print(USAGE);
                return Ok(());
            }
            _ => url = a.clone(),
        }
    }
    if url.is_empty() || slug.is_empty() {
        return Err(usage_err());
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(die("--name must be lowercase a-z, 0-9 and -"));
    }
    let tmp = mktemp()?;
    let result = fetch_into(&tmp, &url, &slug, &pass);
    let _ = fs::remove_dir_all(&tmp);
    result
}

fn fetch_into(tmp: &Path, url: &str, slug: &str, pass: &[String]) -> Done {
    let download = tmp.join("download");
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "60", "-A", USER_AGENT, "-o"])
        .arg(&download)
        .args(["-w", "%{content_type}", url])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .output();
    let ctype = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => return Err(die(&format!("download failed: {url}"))),
    };
    let ext = if ctype.contains("pdf") {
        "pdf"
    } else if ctype.contains("html") {
        "html"
    } else {
        return Err(die(&format!("unsupported content type '{ctype}'")));
    };
    let file = tmp.join(format!("{slug}-{}.{ext}", today()));
    fs::rename(&download, &file).map_err(|e| die(&format!("{}: {e}", file.display())))?;
    let mut add = vec![
        file.to_string_lossy().into_owned(),
        "--url".into(),
        url.into(),
    ];
    add.extend_from_slice(pass);
    cmd_add(&add)
}

pub fn run(argv: Vec<OsString>) -> i32 {
    let args = args::text(argv);
    let done = match args.first().map(String::as_str) {
        Some("add") => cmd_add(&args[1..]),
        Some("fetch") => cmd_fetch(&args[1..]),
        Some("reindex") => reindex(),
        Some("-h" | "--help" | "") | None => {
            print(USAGE);
            Ok(())
        }
        Some(_) => Err(usage_err()),
    };
    done.err().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stem_drops_the_last_extension_only() {
        assert_eq!(stem("a.b.pdf"), "a.b");
        assert_eq!(stem("noext"), "noext");
        assert_eq!(stem(".hidden"), "");
    }
}
