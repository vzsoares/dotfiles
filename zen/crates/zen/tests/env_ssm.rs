//! zen-env against a stub `aws`: the SSM paths the parity suite cannot reach,
//! because the old tool reads SSM through boto3.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const AWS: &str = r#"#!/bin/bash
{ printf aws; for a in "$@"; do printf ' [%s]' "$a"; done; printf '\n'; } >>"$STUB/calls"
if [ -n "$AWS_FAIL" ]; then echo "$AWS_FAIL" >&2; exit 255; fi
while [ $# -gt 0 ]; do [ "$1" = --name ] && name=$2; shift; done
f="$STUB/ssm/$(echo "$name" | tr / _)"
if [ ! -f "$f" ]; then
  echo "An error occurred (ParameterNotFound) when calling the GetParameter operation: x" >&2
  exit 254
fi
printf '{"Parameter": {"Name": "%s", "Value": %s}}\n' "$name" "$(cat "$f")"
"#;
const GUM: &str = "#!/bin/bash\necho \"gum $*\" >>\"$STUB/calls\"\n[ \"$1\" = confirm ] && exit \"${GUM_CONFIRM:-0}\"\nexit 0\n";

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str, ssm: &[(&str, &str)], template: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zen-env-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["bin", "ssm", "work"] {
            fs::create_dir_all(root.join(d)).expect("create sandbox dir");
        }
        for (script, body) in [("aws", AWS), ("gum", GUM)] {
            let p = root.join("bin").join(script);
            fs::write(&p, body).expect("write stub");
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).expect("chmod stub");
        }
        for (path, value) in ssm {
            let json = format!("{:?}", value);
            fs::write(root.join("ssm").join(path.replace('/', "_")), json).expect("write param");
        }
        fs::write(root.join("work/.env.example"), template).expect("write template");
        symlink(env!("CARGO_BIN_EXE_zen"), root.join("bin/zen-env")).expect("link binary");
        Self { root }
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(self.root.join("bin/zen-env"))
            .args(args)
            .current_dir(self.root.join("work"))
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("STUB", &self.root)
            .envs(env.iter().copied())
            .output()
            .expect("run zen-env")
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }

    fn work(&self, name: &str) -> Option<String> {
        fs::read_to_string(Path::new(&self.root).join("work").join(name)).ok()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const TEMPLATE: &str = "# keys\nA=\nB=dflt\nC=\n\nnot a var\nD=\n";

#[test]
fn resolves_env_then_prefix_and_keeps_defaults() {
    let sb = Sandbox::new(
        "resolve",
        &[("/app/dev/A", "x y"), ("/app/C", "p#q")],
        TEMPLATE,
    );
    let out = sb.run(&["-e", "dev", "-p", "/app/", "-y"], &[]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        sb.work(".env").as_deref(),
        Some("# keys\nA=\"x y\"\nB=dflt\nC=\"p#q\"\n\nnot a var\nD=\n")
    );
    let calls = sb.calls();
    let names: Vec<&str> = calls
        .lines()
        .filter_map(|l| l.strip_prefix("aws [ssm] [get-parameter] [--name] ["))
        .filter_map(|l| l.split(']').next())
        .collect();
    assert_eq!(
        names,
        [
            "/app/dev/A",
            "/app/dev/B",
            "/app/B",
            "/app/dev/C",
            "/app/C",
            "/app/dev/D",
            "/app/D"
        ]
    );
    assert!(calls.contains("✗  not found"), "{calls}");
}

#[test]
fn dry_run_prints_and_writes_nothing() {
    let sb = Sandbox::new("dry", &[("/A", "1")], "A=\n");
    let out = sb.run(&["--dry-run"], &[]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "A=1\n\n");
    assert_eq!(sb.work(".env"), None);
}

#[test]
fn profile_and_region_reach_aws() {
    let sb = Sandbox::new("flags", &[("/A", "1")], "A=\n");
    sb.run(&["--profile", "p1", "--region", "eu-west-1", "-y"], &[]);
    assert!(
        sb.calls()
            .contains("[--output] [json] [--profile] [p1] [--region] [eu-west-1]"),
        "{}",
        sb.calls()
    );
}

#[test]
fn declined_confirmation_writes_nothing() {
    let sb = Sandbox::new("decline", &[("/A", "1")], "A=\n");
    let out = sb.run(&[], &[("GUM_CONFIRM", "1")]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(sb.work(".env"), None);
}

#[test]
fn missing_credentials_stop_without_writing() {
    let sb = Sandbox::new("creds", &[], "A=\n");
    let out = sb.run(&["-y"], &[("AWS_FAIL", "Unable to locate credentials. You can configure credentials by running \"aws configure\".")]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        sb.calls().contains("AWS credentials not found"),
        "{}",
        sb.calls()
    );
    assert_eq!(sb.work(".env"), None);
}

#[test]
fn other_aws_errors_are_reported() {
    let sb = Sandbox::new("denied", &[], "A=\n");
    let out = sb.run(&["-y"], &[("AWS_FAIL", "AccessDeniedException: no")]);
    assert_eq!(out.status.code(), Some(1));
    assert!(sb.calls().contains("AWS error: AccessDeniedException: no"));
    assert_eq!(sb.work(".env"), None);
}

#[test]
fn missing_aws_cli_stops_after_the_template_checks() {
    let sb = Sandbox::new("noaws", &[], "A=\n");
    fs::remove_file(sb.root.join("bin/aws")).expect("remove stub");
    let out = sb.run(&["-y"], &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(sb.calls().contains("aws CLI is required"));
}
