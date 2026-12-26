use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zen-tui-clip-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

/// A fake clipboard program in `dir`.
fn stub(dir: &Path, body: &str) -> PathBuf {
    let p = dir.join("fake");
    assert!(fs::write(&p, format!("#!/bin/sh\n{body}\n")).is_ok());
    assert!(fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).is_ok());
    p
}

fn read_with<'a>(dir: &'a Path, cancel: &'a Cancel, ms: u64) -> Read1<'a> {
    Read1 {
        dir,
        cancel,
        until: Instant::now() + Duration::from_millis(ms),
    }
}

fn mac(name: &str, body: &str) -> (Result<Data, Error>, PathBuf) {
    let d = dir(name);
    let bin = stub(&d, body);
    let got = read_with(&d, &Cancel::default(), 5000).mac(&bin);
    (got, d)
}

#[test]
fn mac_reads_what_osascript_answers() {
    // $4 is the script, $5 the PNG path.
    let (got, d) = mac("png", r#"printf PNG > "$5"; echo '{"image":true}'"#);
    assert_eq!(got.map(|g| g.image), Ok(Some(d.join("clip.png"))));
    assert_eq!(fs::read(d.join("clip.png")).ok(), Some(b"PNG".to_vec()));
    let (got, _) = mac("files", r#"echo '{"files":["/a b","/c"]}'"#);
    assert_eq!(got.map(|g| g.files), Ok(vec!["/a b".into(), "/c".into()]));
    let (got, _) = mac("text", r#"printf '%s' '{"text":"hi\nthere"}'"#);
    assert_eq!(got.map(|g| g.text), Ok("hi\nthere".into()));
    let (got, _) = mac("junk", "echo nonsense");
    assert!(matches!(got, Err(Error::Failed(e)) if e.starts_with("unreadable answer")));
    let (got, _) = mac("fail", "echo 'no window server' >&2; exit 1");
    assert_eq!(
        got,
        Err(Error::Failed("fake exited 1: no window server".into()))
    );
}

/// A fake xclip that holds the types `$TYPES`, each read by name.
fn linux(name: &str, types: &str) -> (Result<Data, Error>, PathBuf) {
    let d = dir(name);
    let script = format!(
        r#"case "$4" in
TARGETS) printf '%s\n' {types};;
image/png) printf PNG;;
text/uri-list) printf '# a comment\r\nfile:///a%%20b\r\nhttp://x/y\r\n';;
x-special/gnome-copied-files) printf 'copy\nfile:///g';;
*) printf 'words';;
esac"#
    );
    let bin = stub(&d, &script);
    let got = read_with(&d, &Cancel::default(), 5000).linux(&Tool::xclip(&bin));
    (got, d)
}

#[test]
fn linux_picks_image_then_files_then_text() {
    let (got, d) = linux("l-img", "image/png text/uri-list UTF8_STRING");
    assert_eq!(got.map(|g| g.image), Ok(Some(d.join("clip.png"))));
    let (got, _) = linux("l-uri", "text/uri-list text/plain");
    assert_eq!(got.map(|g| g.files), Ok(vec!["/a b".into()]));
    let (got, _) = linux("l-gnome", "x-special/gnome-copied-files");
    assert_eq!(got.map(|g| g.files), Ok(vec!["/g".into()]));
    let (got, _) = linux("l-text", "TIMESTAMP UTF8_STRING");
    assert_eq!(got.map(|g| g.text), Ok("words".into()));
    let (got, _) = linux("l-none", "TIMESTAMP");
    assert_eq!(got, Ok(Data::default()));
    let d = dir("l-empty");
    let bin = stub(&d, "exit 1");
    let got = read_with(&d, &Cancel::default(), 5000).linux(&Tool::wl(&bin));
    assert_eq!(got, Ok(Data::default()), "an empty clipboard");
}

/// Whether the pid a stub wrote to `file` is gone within two seconds.
fn gone(file: &Path) -> bool {
    let pid = fs::read_to_string(file).unwrap_or_default();
    let Some(pid) = pid.trim().parse().ok().and_then(Pid::from_raw) else {
        return false;
    };
    (0..400).any(|_| {
        let dead = rustix::process::test_kill_process(pid).is_err();
        if !dead {
            thread::sleep(Duration::from_millis(5));
        }
        dead
    })
}

#[test]
fn a_read_past_its_deadline_kills_the_program_and_its_children() {
    let d = dir("slow");
    let bin = stub(
        &d,
        &format!("sleep 30 & echo $! > {}/kid; wait", d.display()),
    );
    let got = read_with(&d, &Cancel::default(), 500).mac(&bin);
    assert_eq!(got, Err(Error::Timeout));
    assert!(gone(&d.join("kid")));
    let listing = read_with(&d, &Cancel::default(), 200).linux(&Tool::xclip(&bin));
    assert_eq!(listing, Err(Error::Timeout), "not an empty clipboard");
}

#[test]
fn a_cancel_from_another_thread_kills_the_read_at_once() {
    let d = dir("cancel");
    let bin = stub(
        &d,
        &format!("sleep 30 & echo $! > {}/kid; wait", d.display()),
    );
    let cancel = Cancel::default();
    let other = cancel.clone();
    let kid = d.join("kid");
    let waiter = {
        let kid = kid.clone();
        thread::spawn(move || {
            while fs::read_to_string(&kid).map_or(true, |s| s.trim().is_empty()) {
                thread::sleep(Duration::from_millis(5));
            }
            other.cancel();
        })
    };
    let got = read_with(&d, &cancel, 20_000).mac(&bin);
    assert!(waiter.join().is_ok());
    assert_eq!(got, Err(Error::Timeout));
    assert!(gone(&kid));
    let again = read_with(&d, &cancel, 5000).mac(&bin);
    assert_eq!(
        again,
        Err(Error::Timeout),
        "a cancelled read starts nothing"
    );
}

#[test]
fn base64_pads() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
}

const ACCENTS: &str = "Olá, ação, coração — R$ 9,90";

/// Runs [`copy`] in a child, whose stdout is a pipe, with only a stand-in
/// pbcopy on PATH. Like the real one, it reads UTF-8 under a UTF-8 locale and
/// MacRoman otherwise.
#[test]
fn a_copy_keeps_accents_in_any_locale() {
    if std::env::var_os(CHILD).is_some() {
        copy(ACCENTS);
        return;
    }
    if !cfg!(target_os = "macos") {
        return;
    }
    let d = dir("accents");
    let got = d.join("got");
    let bin = stub(
        &d,
        &format!(
            r#"case "${{LC_ALL:-${{LC_CTYPE:-$LANG}}}}" in
*UTF-8) cat > '{got}';;
*) /usr/bin/iconv -f MACROMAN -t UTF-8 > '{got}';;
esac"#,
            got = got.display()
        ),
    );
    assert!(fs::rename(bin, d.join("pbcopy")).is_ok());
    let envs: [&[(&str, &str)]; 5] = [
        &[],
        &[("LANG", "C")],
        &[("LC_CTYPE", "C")],
        &[("LC_ALL", "C"), ("LC_CTYPE", "en_US.UTF-8")],
        &[("LANG", "pt_BR.ISO8859-1")],
    ];
    for env in envs {
        let _ = fs::remove_file(&got);
        let out = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .args(["clipboard::tests::a_copy_keeps_accents_in_any_locale"])
                .args(["--exact", "--nocapture"])
                .env_clear()
                .env(CHILD, "1")
                .env("PATH", format!("{}:/bin", d.display()))
                .envs(env.iter().copied())
                .output()
        });
        let out = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        let osc = format!("\x1b]52;c;{}\x07", base64(ACCENTS.as_bytes()));
        assert!(out.is_ok_and(|o| o.contains(&osc)), "{env:?}");
        let text = fs::read_to_string(&got).unwrap_or_default();
        assert_eq!(text, ACCENTS, "{env:?}");
    }
}
