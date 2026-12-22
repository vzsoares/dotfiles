//! zen-pgp: a gum-driven PGP encrypt/decrypt helper over `gpg` (port of
//! scripts/pgp.py).

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use zen_core::paths::which;

use crate::gum::{self, expanduser, py_path, py_suffix};

/// A finished run: the exit code to leave with.
type Done = Result<(), i32>;

fn die(msg: &str, code: i32) -> Done {
    gum::style(&format!("✗ {msg}"), &["--foreground", "1"]);
    Err(code)
}

/// gum's captured answer; an aborted widget ends the tool with 130.
fn ask(args: &[&str]) -> Result<String, i32> {
    gum::capture(args).ok_or(130)
}

fn choose(header: &str, options: &[&str]) -> Result<String, i32> {
    let mut args = vec!["choose", "--header", header];
    args.extend(options);
    ask(&args)
}

fn prompt(placeholder: &str, value: &str) -> Result<String, i32> {
    let mut args = vec!["input", "--placeholder", placeholder];
    if !value.is_empty() {
        args.extend(["--value", value]);
    }
    ask(&args)
}

fn password(placeholder: &str) -> Result<String, i32> {
    ask(&["input", "--password", "--placeholder", placeholder])
}

fn pick_file(header: &str) -> Result<String, i32> {
    let mut selection = ask(&["file", "--header", header])?;
    if selection.is_empty() {
        selection = prompt("Path to file", "")?;
    }
    if selection.is_empty() {
        return die("no file selected", 1).map(|()| String::new());
    }
    let path = py_path(&expanduser(&selection));
    if !Path::new(&path).is_file() {
        return die(&format!("not a file: {path}"), 1).map(|()| String::new());
    }
    Ok(path)
}

fn run_gpg(args: &[&str], passphrase: Option<&str>) -> Done {
    let mut cmd = Command::new("gpg");
    if passphrase.is_some() {
        cmd.args([
            "--batch",
            "--yes",
            "--pinentry-mode",
            "loopback",
            "--passphrase-fd",
            "0",
        ]);
    }
    cmd.args(args);
    let ok = match passphrase {
        Some(p) => cmd.stdin(Stdio::piped()).spawn().and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = writeln!(stdin, "{p}");
            }
            child.wait()
        }),
        None => cmd.status(),
    }
    .is_ok_and(|s| s.success());
    if ok { Ok(()) } else { die("gpg failed", 1) }
}

fn encrypt(target: Option<String>) -> Done {
    let src = match target {
        Some(t) => t,
        None => pick_file("File to encrypt")?,
    };
    let out = format!("{src}.gpg");
    let mode = choose(
        "Encryption mode",
        &["Password (symmetric)", "Recipient key (asymmetric)"],
    )?;
    if mode.starts_with("Password") {
        let passphrase = password("Encryption passphrase")?;
        if passphrase.is_empty() {
            return die("empty passphrase", 1);
        }
        if passphrase != password("Confirm passphrase")? {
            return die("passphrases do not match", 1);
        }
        let algo = choose(
            "Cipher algorithm",
            &[
                "AES256",
                "AES192",
                "AES",
                "TWOFISH",
                "CAMELLIA256",
                "CAMELLIA192",
                "CAMELLIA128",
            ],
        )?;
        run_gpg(
            &[
                "--symmetric",
                "--cipher-algo",
                &algo,
                "--output",
                &out,
                &src,
            ],
            Some(&passphrase),
        )?;
    } else {
        let recipient = prompt("Recipient (email or key id)", "")?;
        if recipient.is_empty() {
            return die("no recipient given", 1);
        }
        run_gpg(
            &[
                "--encrypt",
                "--recipient",
                &recipient,
                "--output",
                &out,
                &src,
            ],
            None,
        )?;
    }
    gum::style(&format!("✓ encrypted → {out}"), &["--foreground", "2"]);
    Ok(())
}

fn decrypt(target: Option<String>) -> Done {
    let src = match target {
        Some(t) => t,
        None => pick_file("File to decrypt")?,
    };
    let (dir, name) = match src.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n),
        None => (String::new(), src.as_str()),
    };
    let suffix = py_suffix(name);
    let default = if matches!(suffix, ".gpg" | ".asc" | ".pgp") {
        format!("{dir}{}", &name[..name.len() - suffix.len()])
    } else {
        format!("{src}.dec")
    };
    let answer = prompt("Output path", &default)?;
    let out = py_path(&expanduser(if answer.is_empty() {
        &default
    } else {
        &answer
    }));
    if Path::new(&out).exists() && !gum::confirm(&format!("{out} exists — overwrite?"), &[]) {
        return die("aborted", 0);
    }
    let mode = choose("Decryption mode", &["Password (symmetric)", "Private key"])?;
    let passphrase = if mode.starts_with("Password") {
        Some(password("Passphrase")?)
    } else {
        None
    };
    run_gpg(
        &["--decrypt", "--output", &out, &src],
        passphrase.as_deref(),
    )?;
    gum::style(&format!("✓ decrypted → {out}"), &["--foreground", "2"]);
    Ok(())
}

pub fn run(args: Vec<OsString>) -> i32 {
    for binary in ["gum", "gpg"] {
        if which(binary).is_none() {
            eprintln!("zen-pgp: `{binary}` not found on PATH");
            return 127;
        }
    }
    let args = zen_core::args::text(args);
    let target = args.get(1).map(|t| py_path(&expanduser(t)));
    let action = match args.first() {
        Some(a) => a.clone(),
        None => match choose("zen-pgp", &["Encrypt", "Decrypt"]) {
            Ok(a) => a.to_lowercase(),
            Err(code) => return code,
        },
    };
    let done = match action.as_str() {
        "encrypt" | "enc" | "e" => encrypt(target),
        "decrypt" | "dec" | "d" => decrypt(target),
        other => die(&format!("unknown action: {other}"), 1),
    };
    done.err().unwrap_or(0)
}
