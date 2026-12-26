//! Prod-action approvals: the bound fields' checks and every refusal of
//! `approval use / check / pending / push / open`. Each consume runs in one
//! BEGIN IMMEDIATE, so one approval is used (and pushed) once.

use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};
use zen_flowdb::rusqlite::params;

use super::ask::prod_question;
use super::store::{
    ANSWER_NOTE, Decision, Inbox, ProdAction, Result, err, now, parse_stamp, stamp,
};
use super::text::{blank, repr, shows, stray_mark};

pub const RELEASE: &str = "release";
pub const PUSH: &str = "push";
pub const RUN: &str = "run";
/// How long an approved prod action can be used after its answer, and a used
/// release pushed after its use.
const OPEN_FOR: Duration = Duration::from_secs(HOURS * 3600);
pub(crate) const HOURS: u64 = 12;
/// How far ahead of the clock a stored time may be.
const CLOCK_SLIP: Duration = Duration::from_secs(5 * 60);
const GIVEN: &str = "approved";
const USED: &str = "used";

fn action_ok(a: &str) -> bool {
    let mut b = a.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn sha_ok(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Validates the bound fields; every failure is a usage error.
pub fn check_prod(p: &ProdAction) -> Result<()> {
    if p.action == RUN {
        return check_run(p);
    }
    if !p.cmd.is_empty() {
        return err(2, "--cmd needs --prod run");
    }
    check_target(p)?;
    if p.sha.is_empty() {
        return err(2, "--sha is required");
    }
    if !sha_ok(&p.sha) {
        return err(
            2,
            format!(
                "--sha must be 40 lowercase hex characters, got {}",
                repr(&p.sha)
            ),
        );
    }
    Ok(())
}

/// The first character of a run's repo or command that the confirm screen
/// would not show for what it is.
fn hidden(p: &ProdAction) -> Option<String> {
    [("--repo", &p.repo), ("--cmd", &p.cmd)]
        .into_iter()
        .find_map(|(flag, s)| {
            let unseen = s.chars().enumerate().find(|(_, c)| !shows(*c));
            let ((i, c), what) = match (unseen, stray_mark(s)) {
                (Some(u), mark) if mark.is_none_or(|m| u.0 <= m.0) => {
                    (u, "is invisible, looks like a space or is not plain text")
                }
                (_, Some(m)) => (m, "is an accent mark with no letter before it"),
                _ => return None,
            };
            Some(format!(
                "{flag} has U+{:04X} as character {}, which {what}",
                u32::from(c),
                i + 1
            ))
        })
}

/// Why an already filed ask cannot be approved, or what was approved cannot
/// run; None for any action but a run.
pub(crate) fn unshowable(p: &ProdAction) -> Option<String> {
    hidden(p).filter(|_| p.action == RUN)
}

/// The user approves exactly what the confirm screen prints, so a run's
/// command must be one line of text that shows.
fn check_run(p: &ProdAction) -> Result<()> {
    if blank(&p.repo) || blank(&p.cmd) {
        err(2, "--prod run needs --repo and --cmd")
    } else if !p.branch.is_empty() || !p.sha.is_empty() {
        err(2, "--prod run binds --cmd, not --branch or --sha")
    } else if let Some(why) = hidden(p) {
        err(
            2,
            format!("{why}; the confirm screen must show exactly what runs, so retype it"),
        )
    } else {
        Ok(())
    }
}

/// Validates action, repo and branch.
pub fn check_target(p: &ProdAction) -> Result<()> {
    if !action_ok(&p.action) {
        err(
            2,
            format!(
                "bad prod action {}: lowercase letters, digits or -",
                repr(&p.action)
            ),
        )
    } else if blank(&p.repo) || blank(&p.branch) {
        err(2, "--repo and --branch are required")
    } else {
        Ok(())
    }
}

fn approve_error(d: &Decision) -> String {
    let picked = d.option_text(&d.answer_option);
    match () {
        _ if d.status == "open" => "not answered".into(),
        _ if d.status != "answered" => d.state(),
        _ if d.answer_kind == "talk" => "resolved in talk, not Approve".into(),
        _ if d.answer_kind == ANSWER_NOTE => "closed by note, not Approve".into(),
        _ if d.answer_kind != "pick" => "answered with free text, not Approve".into(),
        _ if picked != "Approve" => format!("answered {picked}"),
        _ => String::new(),
    }
}

/// Why what was `done` ("approved" or "used") at `then` no longer counts at
/// `at`; empty while it does.
fn window(done: &str, then: &str, at: Option<DateTime<Utc>>) -> String {
    let (Some(then), Some(at)) = (parse_stamp(then), at) else {
        return format!("the time it was {done} cannot be read; file the ask again");
    };
    let show = |t: DateTime<Utc>| t.with_timezone(&Local).format("%Y-%m-%d %H:%M %:z");
    let ahead = then - at;
    if ahead.to_std().is_ok_and(|d| d > CLOCK_SLIP) {
        return format!(
            "{done} at {}, ahead of the clock at {}; file the ask again",
            show(then),
            show(at)
        );
    }
    if (-ahead).to_std().is_ok_and(|d| d > OPEN_FOR) {
        let limit = if done == USED {
            format!("a used release can push for {HOURS} hours")
        } else {
            format!("an approval lasts {HOURS} hours")
        };
        return format!("{done} at {}, and {limit}; file the ask again", show(then));
    }
    String::new()
}

/// Why a used release cannot push at `at`: it was used too long ago, or was
/// not used in time.
fn push_window(answered_at: &str, used_at: &str, at: DateTime<Utc>) -> String {
    let used = window(USED, used_at, Some(at));
    if used.is_empty() {
        window(GIVEN, answered_at, parse_stamp(used_at))
    } else {
        used
    }
}

/// Whether an answer given at `then` is older than an approval lasts.
pub(crate) fn past_hours(then: &str) -> bool {
    let age = parse_stamp(then).map(|t| (now() - t).to_std());
    age.is_some_and(|a| a.is_ok_and(|a| a > OPEN_FOR))
}

/// Whether an approved action ran: a release once its push went out, any other
/// when its approval was used.
pub fn has_run(p: &ProdAction) -> bool {
    if p.action == RELEASE {
        !p.pushed_at.is_empty()
    } else {
        !p.used_at.is_empty()
    }
}

/// Why an approved action that has not run can no longer run; empty while it can.
pub fn approval_ended(d: &Decision, p: &ProdAction) -> String {
    if let Some(why) = unshowable(p) {
        why
    } else if p.used_at.is_empty() {
        window(GIVEN, &d.answered_at, Some(now()))
    } else {
        push_window(&d.answered_at, &p.used_at, now())
    }
}

/// Compares the bound fields; an empty `want.sha` matches any sha.
fn mismatch(p: &ProdAction, want: &ProdAction) -> String {
    if p.action != want.action {
        format!(
            "action mismatch: approved {}, requested {}",
            p.action, want.action
        )
    } else if p.repo != want.repo {
        format!(
            "repo mismatch: approved {}, requested {}",
            p.repo, want.repo
        )
    } else if p.cmd != want.cmd {
        format!(
            "command mismatch: approved {}, requested {}",
            repr(&p.cmd),
            repr(&want.cmd)
        )
    } else if p.branch != want.branch {
        format!(
            "branch mismatch: approved {}, releasing {}",
            p.branch, want.branch
        )
    } else if !want.sha.is_empty() && p.sha != want.sha {
        format!("sha mismatch: approved {}, releasing {}", p.sha, want.sha)
    } else {
        String::new()
    }
}

/// A used release approval whose push has not landed yet.
pub struct Pending {
    pub id: String,
    pub sha: String,
}

/// An approved prod action still to run: unused, or a used release not pushed.
pub struct OpenApproval {
    pub id: String,
    pub state: &'static str,
    pub answered_at: String,
    pub p: ProdAction,
}

impl OpenApproval {
    pub fn line(&self) -> String {
        let q = prod_question(&self.p);
        format!(
            "{} {} {}",
            self.id,
            self.state,
            q.strip_suffix('?').unwrap_or(&q)
        )
    }

    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "state": self.state,
            "action": self.p.action,
            "repo": self.p.repo,
            "branch": self.p.branch,
            "sha": self.p.sha,
            "cmd": self.p.cmd,
            "answered_at": self.answered_at,
        })
    }
}

const APPROVED: &str = "FROM decisions d JOIN prod_actions a ON a.decision_id = d.id \
    JOIN decision_options o ON o.decision_id = d.id AND o.letter = d.answer_option \
    WHERE d.status = 'answered' AND d.answer_kind = 'pick' AND o.text = 'Approve'";

impl Inbox {
    /// The approval `id` with its decision, or the unknown-id or not-prod refusal.
    fn prod_ask(&self, id: &str) -> Result<(Decision, ProdAction)> {
        let d = match self.get(id) {
            Ok(d) => d,
            Err(e) if e.code == 4 => return Err(e),
            Err(_) => return err(1, format!("approval {id}: unknown id")),
        };
        match d.prod.clone() {
            Some(p) => Ok((d, p)),
            None => err(1, format!("approval {id}: not a prod-action ask")),
        }
    }

    /// Checks that `id` approves `want` and, when `by` is set, marks it used.
    pub fn approval(&self, id: &str, want: &ProdAction, by: &str) -> Result<ProdAction> {
        check_prod(want)?;
        self.immediate(|ib| {
            let (d, mut p) = ib.prod_ask(id)?;
            let mut reason = approve_error(&d);
            if reason.is_empty() && !p.used_at.is_empty() {
                reason = format!("already used by {} at {}", p.used_by, p.used_at);
            }
            if reason.is_empty() {
                reason = mismatch(&p, want);
            }
            if reason.is_empty() {
                reason = window(GIVEN, &d.answered_at, Some(now()));
            }
            if !reason.is_empty() {
                return err(1, format!("approval {id}: {reason}"));
            }
            if !by.is_empty() {
                ib.consume(id, &mut p, by)?;
            }
            Ok(p)
        })
    }

    fn consume(&self, id: &str, p: &mut ProdAction, by: &str) -> Result<()> {
        p.used_at = stamp();
        p.used_by = by.to_owned();
        let n = self.exec(
            "UPDATE prod_actions SET used_at = ?1, used_by = ?2 WHERE decision_id = ?3 AND used_at = ''",
            params![p.used_at, p.used_by, id],
        )?;
        if n != 1 {
            return err(1, format!("approval {id}: already used"));
        }
        self.open_ready()?;
        Ok(())
    }

    /// The oldest approved, unused ask bound to exactly `want` that can still be
    /// used, consumed when `by` is set.
    pub fn approval_match(&self, want: &ProdAction, by: &str) -> Result<(String, ProdAction)> {
        check_prod(want)?;
        self.immediate(|ib| {
            let found: Vec<(String, String)> = {
                let mut q = ib.conn.prepare(&format!(
                    "SELECT d.id, d.answered_at {APPROVED} AND a.action = ?1 AND a.repo = ?2 \
                     AND a.branch = ?3 AND a.sha = ?4 AND a.cmd = ?5 AND a.used_at = '' \
                     ORDER BY d.created_at, d.rowid"
                ))?;
                let rows = q.query_map(
                    params![want.action, want.repo, want.branch, want.sha, want.cmd],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                rows.collect::<std::result::Result<_, _>>()?
            };
            let at = now();
            let mut refused = None;
            let mut usable = None;
            for (id, answered_at) in found {
                let reason = window(GIVEN, &answered_at, Some(at));
                if reason.is_empty() {
                    usable = Some(id);
                    break;
                }
                refused = Some(format!("approval {id}: {reason}"));
            }
            let Some(id) = usable else {
                let q = prod_question(want);
                return err(
                    1,
                    refused.unwrap_or_else(|| {
                        format!(
                            "no approved unused ask for {}",
                            q.strip_suffix('?').unwrap_or(&q)
                        )
                    }),
                );
            };
            let mut p = want.clone();
            if !by.is_empty() {
                ib.consume(&id, &mut p, by)?;
            }
            Ok((id, p))
        })
    }

    /// Used release approvals for repo and branch that can still push, oldest first.
    pub fn releases_pending(&self, repo: &str, branch: &str) -> Result<Vec<Pending>> {
        check_target(&ProdAction {
            action: RELEASE.into(),
            repo: repo.into(),
            branch: branch.into(),
            ..ProdAction::default()
        })?;
        let mut q = self.conn.prepare(&format!(
            "SELECT d.id, a.sha, d.answered_at, a.used_at {APPROVED} AND a.action = ?1 AND a.repo = ?2 AND a.branch = ?3 \
             AND a.used_at != '' AND a.pushed_at = '' ORDER BY d.created_at, d.rowid"
        ))?;
        let rows = q.query_map(params![RELEASE, repo, branch], |r| {
            let p = Pending {
                id: r.get(0)?,
                sha: r.get(1)?,
            };
            Ok((p, r.get(2)?, r.get(3)?))
        })?;
        let rows: Vec<(Pending, String, String)> = rows.collect::<std::result::Result<_, _>>()?;
        let at = now();
        Ok(rows
            .into_iter()
            .filter(|(_, answered, used)| push_window(answered, used, at).is_empty())
            .map(|(p, ..)| p)
            .collect())
    }

    /// Prod asks answered Approve within 12 hours that are unused, or a used
    /// release not yet pushed, oldest first.
    pub fn approvals_open(&self) -> Result<Vec<OpenApproval>> {
        let mut q = self.conn.prepare(&format!(
            "SELECT d.id, d.answered_at, a.action, a.repo, a.branch, a.sha, a.cmd, a.used_at {APPROVED} \
             AND (a.used_at = '' OR (a.action = ?1 AND a.pushed_at = '')) \
             ORDER BY d.created_at, d.rowid"
        ))?;
        let rows = q.query_map(params![RELEASE], |r| {
            let used_at: String = r.get(7)?;
            Ok(OpenApproval {
                id: r.get(0)?,
                state: if used_at.is_empty() {
                    "approved"
                } else {
                    "used"
                },
                answered_at: r.get(1)?,
                p: ProdAction {
                    action: r.get(2)?,
                    repo: r.get(3)?,
                    branch: r.get(4)?,
                    sha: r.get(5)?,
                    cmd: r.get(6)?,
                    used_at,
                    ..ProdAction::default()
                },
            })
        })?;
        let mut open: Vec<OpenApproval> = rows.collect::<std::result::Result<_, _>>()?;
        let at = now();
        open.retain(|o| {
            window(GIVEN, &o.answered_at, Some(at)).is_empty() && unshowable(&o.p).is_none()
        });
        Ok(open)
    }

    /// Records `sha` as the one push the used release approval `id` lets through.
    pub fn release_push(
        &self,
        id: &str,
        repo: &str,
        branch: &str,
        sha: &str,
        by: &str,
    ) -> Result<ProdAction> {
        let mut want = ProdAction {
            action: RELEASE.into(),
            repo: repo.into(),
            branch: branch.into(),
            sha: sha.into(),
            ..ProdAction::default()
        };
        check_prod(&want)?;
        want.sha.clear();
        self.immediate(|ib| {
            let (d, mut p) = ib.prod_ask(id)?;
            let mut reason = approve_error(&d);
            if reason.is_empty() {
                reason = if p.used_at.is_empty() {
                    "not used by zen-release".into()
                } else if !p.pushed_at.is_empty() {
                    format!("already pushed by {} at {}", p.pushed_by, p.pushed_at)
                } else {
                    mismatch(&p, &want)
                };
            }
            if reason.is_empty() {
                reason = push_window(&d.answered_at, &p.used_at, now());
            }
            if !reason.is_empty() {
                return err(1, format!("approval {id}: {reason}"));
            }
            p.pushed_sha = sha.into();
            p.pushed_at = stamp();
            p.pushed_by = by.into();
            let n = ib.exec(
                "UPDATE prod_actions SET pushed_sha = ?1, pushed_at = ?2, pushed_by = ?3 \
                 WHERE decision_id = ?4 AND used_at != '' AND pushed_at = ''",
                params![p.pushed_sha, p.pushed_at, p.pushed_by, id],
            )?;
            if n != 1 {
                return err(1, format!("approval {id}: already pushed"));
            }
            ib.open_ready()?;
            Ok(p)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(sha: &str) -> ProdAction {
        ProdAction {
            action: RELEASE.into(),
            repo: "r".into(),
            branch: "main".into(),
            sha: sha.into(),
            ..ProdAction::default()
        }
    }

    #[test]
    fn checks() {
        let sha = "a".repeat(40);
        assert!(check_prod(&release(&sha)).is_ok());
        let e = |p: ProdAction| check_prod(&p).err().map(|e| (e.code, e.msg));
        assert_eq!(
            e(release(&"A".repeat(40))).map(|x| x.1),
            Some(format!(
                "--sha must be 40 lowercase hex characters, got '{}'",
                "A".repeat(40)
            ))
        );
        assert_eq!(
            e(release("")).map(|x| x.1).as_deref(),
            Some("--sha is required")
        );
        let mut bad = release(&sha);
        bad.action = "Rel".into();
        assert_eq!(
            e(bad).map(|x| x.1).as_deref(),
            Some("bad prod action 'Rel': lowercase letters, digits or -")
        );
        let run = |cmd: &str| ProdAction {
            action: RUN.into(),
            repo: "r".into(),
            cmd: cmd.into(),
            ..ProdAction::default()
        };
        assert!(check_prod(&run("just migrate")).is_ok());
        for (cmd, code_point, at) in [
            ("a\u{2028}b", "U+2028", 2),
            ("a\rb", "U+000D", 2),
            ("a \x1b[2Kb", "U+001B", 3),
            ("a \u{202e}b", "U+202E", 3),
            ("a\u{a0}b", "U+00A0", 2),
            ("é\u{3164}", "U+3164", 2),
            ("ls\u{2800}-l", "U+2800", 3),
            ("a\u{fe0f}", "U+FE0F", 2),
            ("a\u{e0100}", "U+E0100", 2),
        ] {
            let want = format!("--cmd has {code_point} as character {at}, ");
            let got = e(run(cmd));
            assert!(
                got.as_ref()
                    .is_some_and(|x| x.0 == 2 && x.1.starts_with(&want)),
                "{cmd:?} {got:?}"
            );
        }
        assert_eq!(
            e(run("ls /\u{301}x")).map(|x| x.1).as_deref(),
            Some(
                "--cmd has U+0301 as character 5, which is an accent mark with no letter before \
                 it; the confirm screen must show exactly what runs, so retype it"
            )
        );
        let mut repo = run("ls");
        repo.repo = "co\u{3164}re".into();
        assert!(e(repo).is_some_and(|x| x.1.starts_with("--repo has U+3164 as character 3, ")));
        assert!(check_prod(&run("psql -c \"select 'não é já'\" --x='a b'")).is_ok());
    }
}
