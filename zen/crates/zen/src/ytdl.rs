//! zen-ytdl: interactive yt-dlp downloader with a WhatsApp-safe re-encode
//! (port of scripts/ytdl.py). Downloading stays with yt-dlp, encoding with ffmpeg.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use zen_core::args;
use zen_core::out::print;
use zen_core::paths::which;

use crate::gum::{self, expanduser, py_path, py_suffix};

const VIDEO_RESOLUTIONS: [&str; 5] = ["360", "480", "720", "1080", "best"];
const AUDIO_FORMATS: [&str; 3] = ["mp3", "m4a", "opus"];
const USAGE: &str = "Usage: zen-ytdl [OPTIONS] [URL]";
const HELP: &str = "Usage: zen-ytdl [OPTIONS] [URL]

  Interactive yt-dlp downloader with a WhatsApp-safe re-encode.

Arguments:
  [URL]  Video URL (prompted if omitted).

Options:
  -f, --format TEXT          video | audio (prompted if omitted).
  -r, --resolution TEXT      Max height: 360|480|720|1080|best.
  -a, --audio-format TEXT    Audio container: mp3|m4a|opus.  [default: mp3]
  -s, --start TEXT           Trim start (e.g. 0:15 or 12). Blank = start.
  -e, --end TEXT             Trim end (e.g. 1:30 or 90). Blank = end.
  -o, --output PATH          Destination directory.  [default: cwd]
  --no-fix                   Skip the WhatsApp re-encode; keep raw file.
  --keep-raw                 Keep the downloaded source alongside the fix.
  -y, --yes                  Headless: no prompts, use flags/defaults.
  --help                     Show this message and exit.
";

/// A finished run: the exit code to leave with.
type Done<T = ()> = Result<T, i32>;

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

/// An aborted gum widget is typer's `Abort`.
fn ask(args: &[&str]) -> Done<String> {
    gum::capture(args).ok_or_else(|| {
        eprintln!("Aborted!");
        1
    })
}

fn choose(header: &str, options: &[&str]) -> Done<String> {
    let mut args = vec!["choose", "--header", header];
    args.extend(options);
    ask(&args)
}

fn input(header: &str, placeholder: &str) -> Done<String> {
    let mut args = vec!["input", "--header", header];
    if !placeholder.is_empty() {
        args.extend(["--placeholder", placeholder]);
    }
    ask(&args)
}

/// Child with inherited stdio so progress shows live.
fn run_cmd(program: &str, args: &[String]) -> Done {
    let ok = Command::new(program)
        .args(args)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        Ok(())
    } else {
        Err(fail(&format!("Command failed: {program}")))
    }
}

fn build_format(kind: &str, resolution: &str) -> String {
    if kind == "audio" {
        "bestaudio/best".into()
    } else if resolution == "best" {
        "bv*+ba/b".into()
    } else {
        format!("bv*[height<={resolution}]+ba/b[height<={resolution}]/b")
    }
}

/// yt-dlp's `--download-sections` spec, or `None` for the whole video.
fn build_section(start: &str, end: &str) -> Option<String> {
    if start.is_empty() && end.is_empty() {
        return None;
    }
    let s = if start.is_empty() { "0" } else { start };
    let e = if end.is_empty() { "inf" } else { end };
    Some(format!("*{s}-{e}"))
}

/// `tempfile.mkdtemp(prefix)`: a fresh 0700 directory under `$TMPDIR`.
fn mkdtemp(prefix: &str) -> Done<PathBuf> {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let base = std::env::var_os("TMPDIR")
        .filter(|t| !t.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
        ^ u64::from(std::process::id()).rotate_left(32);
    for _ in 0..100 {
        let mut name = String::from(prefix);
        for _ in 0..8 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            name.push(CHARS[(seed >> 33) as usize % CHARS.len()] as char);
        }
        let path = base.join(name);
        if fs::DirBuilder::new().mode(0o700).create(&path).is_ok() {
            return Ok(path);
        }
    }
    eprintln!(
        "zen-ytdl: cannot create a temp dir under {}",
        base.display()
    );
    Err(1)
}

struct Fetch<'a> {
    url: &'a str,
    kind: &'a str,
    resolution: &'a str,
    audio_format: &'a str,
    section: Option<&'a str>,
}

/// Downloads into a temp dir and returns the file yt-dlp reports.
fn download(f: &Fetch) -> Done<PathBuf> {
    let tmp = mkdtemp("zen-ytdl-")?;
    let path_file = tmp.join(".filepath");
    let mut cmd: Vec<String> = vec![
        "--no-simulate".into(),
        "--print-to-file".into(),
        "after_move:filepath".into(),
        path_file.to_string_lossy().into_owned(),
        "-o".into(),
        tmp.join("%(title)s.%(ext)s").to_string_lossy().into_owned(),
        "-f".into(),
        build_format(f.kind, f.resolution),
    ];
    if let Some(section) = f.section {
        cmd.extend(["--download-sections", section, "--force-keyframes-at-cuts"].map(String::from));
    }
    if f.kind == "audio" {
        cmd.extend(
            [
                "-x",
                "--audio-format",
                f.audio_format,
                "--audio-quality",
                "0",
            ]
            .map(String::from),
        );
    } else {
        cmd.extend(["--merge-output-format", "mp4"].map(String::from));
    }
    cmd.push(f.url.to_string());
    run_cmd("yt-dlp", &cmd)?;
    match fs::read_to_string(&path_file) {
        Ok(text) => Ok(PathBuf::from(text.trim())),
        Err(_) => {
            let code = fail("yt-dlp did not report an output file.");
            let _ = fs::remove_dir_all(&tmp);
            Err(code)
        }
    }
}

fn probe_height(src: &Path) -> Option<u64> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=height",
            "-of",
            "csv=p=0",
        ])
        .arg(src)
        .stdout(Stdio::piped())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Re-encodes to H.264 + AAC + faststart with even dimensions.
fn whatsapp_fix(src: &Path, dst: &Path) -> Done {
    let profile = if probe_height(src).is_some_and(|h| h > 0 && h <= 720) {
        "baseline"
    } else {
        "high"
    };
    let args: Vec<String> = [
        "-y",
        "-loglevel",
        "error",
        "-stats",
        "-i",
        &src.to_string_lossy(),
        "-c:v",
        "libx264",
        "-profile:v",
        profile,
        "-pix_fmt",
        "yuv420p",
        "-vf",
        "scale=trunc(iw/2)*2:trunc(ih/2)*2",
        "-c:a",
        "aac",
        "-b:a",
        "128k",
        "-movflags",
        "+faststart",
        &dst.to_string_lossy(),
    ]
    .map(String::from)
    .into();
    run_cmd("ffmpeg", &args)
}

/// `path`, or `stem (n).ext` for the first n that is free.
fn unique(path: PathBuf) -> PathBuf {
    if !path.exists() {
        return path;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let suffix = py_suffix(&name);
    let stem = &name[..name.len() - suffix.len()];
    let parent = path.parent().unwrap_or(Path::new(""));
    let mut n = 1;
    loop {
        let candidate = parent.join(format!("{stem} ({n}){suffix}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// `shutil.move`: a rename, else a copy and delete across filesystems.
fn move_file(from: &Path, to: &Path) -> Done {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)
        .and_then(|_| fs::remove_file(from))
        .map_err(|e| {
            eprintln!("zen-ytdl: {}: {e}", to.display());
            1
        })
}

fn usage_error(msg: &str) -> i32 {
    eprintln!("{USAGE}\nTry 'zen-ytdl --help' for help.\n\nError: {msg}");
    2
}

pub fn run(argv: Vec<OsString>) -> i32 {
    match go(args::text(argv)) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

fn go(argv: Vec<String>) -> Done {
    let parsed = args::parse(
        &argv,
        &["--no-fix", "--keep-raw", "--yes", "-y", "--help"],
        &[
            "--format",
            "-f",
            "--resolution",
            "-r",
            "--audio-format",
            "-a",
            "--start",
            "-s",
            "--end",
            "-e",
            "--output",
            "-o",
        ],
    )
    .map_err(|e| usage_error(&e))?;
    if parsed.flag("--help") {
        print(HELP);
        return Ok(());
    }
    if parsed.pos.len() > 1 {
        return Err(usage_error(&format!(
            "Got unexpected extra argument ({})",
            parsed.pos[1..].join(" ")
        )));
    }
    let opt = |long: &str, short: &str| {
        parsed
            .value(long)
            .or_else(|| parsed.value(short))
            .map(String::from)
    };
    let mut url = parsed.pos.first().cloned().unwrap_or_default();
    let fmt = opt("--format", "-f").unwrap_or_default();
    let mut resolution = opt("--resolution", "-r").unwrap_or_default();
    let mut audio_format = opt("--audio-format", "-a").unwrap_or_else(|| "mp3".into());
    let mut start = opt("--start", "-s").unwrap_or_default();
    let mut end = opt("--end", "-e").unwrap_or_default();
    let output = match opt("--output", "-o") {
        Some(o) => PathBuf::from(py_path(&expanduser(&o))),
        None => std::env::current_dir().unwrap_or_default(),
    };
    let no_fix = parsed.flag("--no-fix");
    let keep_raw = parsed.flag("--keep-raw");

    for tool in ["yt-dlp", "ffmpeg", "ffprobe", "gum"] {
        if which(tool).is_none() {
            println!("Error: {tool} is required and was not found on PATH.");
            return Err(1);
        }
    }

    let headless =
        parsed.flag("--yes") || parsed.flag("-y") || !rustix::termios::isatty(std::io::stdin());

    if url.is_empty() {
        if headless {
            return Err(fail("Error: a URL is required in headless mode."));
        }
        url = input("Video URL", "https://youtube.com/watch?v=...")?;
    }
    if url.is_empty() {
        eprintln!("Aborted!");
        return Err(1);
    }

    let mut kind = fmt.to_lowercase();
    if kind != "video" && kind != "audio" {
        kind = if headless {
            "video".into()
        } else {
            choose("Download", &["video", "audio"])?
        };
    }
    if kind == "video" {
        if !VIDEO_RESOLUTIONS.contains(&resolution.as_str()) {
            resolution = if headless {
                "720".into()
            } else {
                choose("Max resolution", &VIDEO_RESOLUTIONS)?
            };
        }
    } else if !AUDIO_FORMATS.contains(&audio_format.as_str()) {
        audio_format = if headless {
            "mp3".into()
        } else {
            choose("Audio format", &AUDIO_FORMATS)?
        };
    }

    if !headless
        && start.is_empty()
        && end.is_empty()
        && gum::confirm("Trim a section?", &["--default=false"])
    {
        start = input("Start (blank = beginning)", "0:15")?;
        end = input("End (blank = end)", "1:30")?;
    }

    let section = build_section(&start, &end);
    if section.is_some() {
        info(&format!(
            "Trimming section {} -> {}",
            if start.is_empty() { "start" } else { &start },
            if end.is_empty() { "end" } else { &end }
        ));
    }

    if let Err(e) = fs::create_dir_all(&output) {
        eprintln!("zen-ytdl: {}: {e}", output.display());
        return Err(1);
    }

    info(&format!("Downloading {kind} from {url} ..."));
    let raw = download(&Fetch {
        url: &url,
        kind: &kind,
        resolution: if resolution.is_empty() {
            "best"
        } else {
            &resolution
        },
        audio_format: &audio_format,
        section: section.as_deref(),
    })?;
    let tmpdir = raw.parent().unwrap_or(Path::new(".")).to_path_buf();
    let name = raw
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let suffix = py_suffix(&name);
    let stem = &name[..name.len() - suffix.len()];

    let final_path = if kind == "video" && !no_fix {
        info("Re-encoding for WhatsApp compatibility ...");
        let final_path = unique(output.join(format!("{stem}.mp4")));
        whatsapp_fix(&raw, &final_path)?;
        if keep_raw && suffix.to_lowercase() != ".mp4" {
            let kept = unique(output.join(format!("{stem}.raw{suffix}")));
            move_file(&raw, &kept)?;
            info(&format!("Kept source: {}", kept.display()));
        }
        final_path
    } else {
        let final_path = unique(output.join(&name));
        move_file(&raw, &final_path)?;
        final_path
    };

    let _ = fs::remove_dir_all(&tmpdir);
    style(&format!("Done -> {}", final_path.display()), "82");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_section_specs() {
        assert_eq!(build_format("audio", "720"), "bestaudio/best");
        assert_eq!(build_format("video", "best"), "bv*+ba/b");
        assert_eq!(
            build_format("video", "480"),
            "bv*[height<=480]+ba/b[height<=480]/b"
        );
        assert_eq!(build_section("", ""), None);
        assert_eq!(build_section("0:15", "").as_deref(), Some("*0:15-inf"));
        assert_eq!(build_section("", "90").as_deref(), Some("*0-90"));
    }

    #[test]
    fn unique_numbers_the_name_before_its_suffix() {
        let dir = mkdtemp("zen-ytdl-test-").unwrap_or_default();
        let first = dir.join("a.b.mp4");
        assert_eq!(unique(first.clone()), first);
        let _ = fs::write(&first, "");
        assert_eq!(unique(first.clone()), dir.join("a.b (1).mp4"));
        let _ = fs::write(dir.join("a.b (1).mp4"), "");
        assert_eq!(unique(first), dir.join("a.b (2).mp4"));
        let _ = fs::remove_dir_all(&dir);
    }
}
