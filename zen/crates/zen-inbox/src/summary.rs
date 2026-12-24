use super::{
    am, out,
    pass::group_by_session,
    send::undelivered_sql,
    store::{Decision, Inbox, Result, age, compare_id, now, sort_by_id, stale_cutoff},
    text::{self, blank, plain, rstrip},
};
use zen_core::py;

/// Text lines are measured in code points, as the Go list does.
fn wrap(text: &str, width: usize, first: &str, rest: &str) -> Vec<String> {
    text::wrap(text, width, first, rest, |_| 1)
}

fn width() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .or_else(|| {
            rustix::termios::tcgetwinsize(std::io::stdout())
                .ok()
                .map(|w| usize::from(w.ws_col))
                .filter(|n| *n > 0)
        })
        .unwrap_or(80)
        .max(20)
}
fn id_list(ds: &[Decision]) -> String {
    ds.iter()
        .map(|d| d.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}
pub fn render(ib: &Inbox) -> Result<()> {
    let sessions = ib.am.sessions();
    let width = width();
    let at = now();
    let open = ib.select("status='open'", [])?;
    let held = ib.select("delivery='held'", [])?;
    let undelivered = ib.select(&undelivered_sql(1), [stale_cutoff()])?;
    let waiting = ib.select("delivery='waiting'", [])?;
    let mut by_age = open.clone();
    by_age.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| compare_id(&a.id, &b.id))
    });
    let groups = group_by_session(by_age);
    let mut lines = Vec::new();
    for (sid, ds) in &groups {
        let oldest = &ds[0];
        let mut sorted = ds.clone();
        sort_by_id(&mut sorted);
        let mut tasks = Vec::new();
        for d in &sorted {
            if !tasks.contains(&d.task) {
                tasks.push(d.task.clone());
            }
        }
        let title = if tasks.len() == 1 {
            ds.iter()
                .find(|d| !d.title.is_empty())
                .map_or("", |d| d.title.as_str())
        } else {
            ""
        };
        let task = tasks
            .iter()
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(", ");
        let status = am::status(am::find(&sessions, sid));
        let gate = if ds.iter().any(|d| d.gate) {
            " · gate"
        } else {
            ""
        };
        lines.extend(wrap(
            &format!(
                "{} · {} · {} open · {} · [{status}]{gate}",
                oldest.session_name,
                rstrip(&format!("{task} {}", plain(title))),
                ds.len(),
                age(&oldest.created_at, at)
            ),
            width,
            "",
            "    ",
        ));
    }
    let mut seen = Vec::new();
    for h in &held {
        let key = (&h.session_id, &h.task);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let waiting: Vec<_> = open
            .iter()
            .filter(|d| d.session_id == h.session_id && d.task == h.task && d.prod.is_none())
            .cloned()
            .collect();
        if waiting.is_empty() {
            continue;
        }
        let hs: Vec<_> = held
            .iter()
            .filter(|d| d.session_id == h.session_id && d.task == h.task)
            .cloned()
            .collect();
        let name = &held
            .iter()
            .rev()
            .find(|d| d.session_id == h.session_id)
            .unwrap_or(h)
            .session_name;
        lines.extend(wrap(
            &format!(
                "held · {name}: {} held until {}",
                id_list(&hs),
                id_list(&waiting)
            ),
            width,
            "",
            "    ",
        ));
    }
    for (kind, ds) in [("failed", undelivered), ("waiting", waiting)] {
        for (sid, batch) in group_by_session(ds) {
            let d = &batch[0];
            let reason = if d.delivery_error.is_empty() {
                &d.delivery
            } else {
                &d.delivery_error
            };
            let retry = if kind == "failed" {
                format!("; zen-inbox retry {sid}")
            } else {
                String::new()
            };
            lines.extend(wrap(
                &format!(
                    "{kind} · {}: {} ({reason}){retry}",
                    d.session_name,
                    id_list(&batch)
                ),
                width,
                "",
                "    ",
            ));
        }
    }
    for line in ib.waits_lines()? {
        lines.extend(wrap(&line, width, "", "    "));
    }
    if lines.is_empty() {
        out("inbox empty");
    } else {
        out(&lines.join("\n"));
    }
    for (sid, _) in groups {
        let ds = ib.select("session_id = ? AND status = 'open'", [&sid])?;
        let mut lines = Vec::new();
        let mut tasks = Vec::new();
        for d in &ds {
            if tasks.contains(&d.task) {
                continue;
            }
            tasks.push(d.task.clone());
            lines.extend(wrap(
                rstrip(&format!("#{} {}", d.task, d.title)),
                width,
                "",
                "  ",
            ));
            if !blank(&d.brief) {
                lines.extend(wrap(&d.brief, width, "  ", "  "));
            }
            let mut metadata = Vec::new();
            let session = am::find(&sessions, &sid);
            if let Some(s) = session {
                if py::truthy(s.get("group")) {
                    metadata.push(py::str_of(&s["group"]));
                }
                if py::truthy(s.get("directory")) {
                    let dir = py::str_of(&s["directory"]);
                    if let Some(name) = dir.rsplit('/').find(|p| !p.is_empty() && *p != ".") {
                        metadata.push(name.to_owned());
                    }
                }
            }
            let name = if metadata.is_empty() {
                d.session_name.clone()
            } else {
                format!("{} ({})", d.session_name, metadata.join(", "))
            };
            let oldest = ds
                .iter()
                .filter(|x| x.task == d.task)
                .map(|x| x.created_at.as_str())
                .min()
                .unwrap_or("");
            lines.extend(wrap(
                &format!(
                    "asked by {name} · {} · {}",
                    am::status(session),
                    age(oldest, at)
                ),
                width,
                "",
                "",
            ));
        }
        for d in &ds {
            lines.push(String::new());
            let gate = if d.gate { " gate" } else { "" };
            let manual = if d.kind == "manual" { " manual" } else { "" };
            let amended = if d.amended { " (amended)" } else { "" };
            lines.extend(wrap(
                &format!("{}{gate}{manual}{amended}  {}", d.id, d.question),
                width,
                "",
                "  ",
            ));
            if !blank(&d.body) {
                lines.extend(wrap(d.body.trim_end_matches('\n'), width, "  ", "  "));
            }
            if !blank(&d.context) {
                lines.extend(wrap(&d.context, width, "│ ", "  "));
            }
            for (letter, option) in &d.options {
                let mark = if *letter == d.rec { "  ← rec" } else { "" };
                lines.extend(wrap(
                    &format!("{option}{mark}"),
                    width,
                    &format!("{letter}) "),
                    "   ",
                ));
            }
        }
        out(&format!("\n{}", lines.join("\n")));
    }
    Ok(())
}
