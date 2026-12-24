//! Board reads and writes: ranking, notes, checklists and counts.

use chrono::{DateTime, Local, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde_json::{Map, Value, json};
use zen_core::time::iso_epoch;
use zen_notion::{Client, Config, Error, Result, Task, arr, parse_task, query, text};

pub const IN_PROGRESS: &str = "In Progress";
const TODO: &str = "🧱 To Do";
const BLOCKED: &str = "Blocked";
pub const DONE: &str = "✅ Done";
pub const WONT_DO: &str = "🗑️ Won't Do";
const INBOX: &str = "";
const HUMAN_ONLY: &str = "Human Only";
const HUMAN_APPROVAL: &str = "Human Approval";
const HIGH: &str = "High";
const PRIORITY_ORDER: [&str; 3] = [HIGH, "Medium", "Low"];
pub const STATUS_ORDER: [&str; 4] = [IN_PROGRESS, TODO, BLOCKED, INBOX];
const STALE_STATUSES: [&str; 3] = [IN_PROGRESS, TODO, BLOCKED];

/// `$ZEN_BOARD_NOW` (RFC 3339) pins the clock, for tests.
pub fn now() -> DateTime<Utc> {
    std::env::var("ZEN_BOARD_NOW")
        .ok()
        .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
        .map_or_else(Utc::now, |d| d.with_timezone(&Utc))
}

pub fn today() -> NaiveDate {
    now().with_timezone(&Local).date_naive()
}

/// UTC ISO as zen-inbox's Stamp, so stored times compare as text.
pub fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

pub fn local_midnight() -> DateTime<Utc> {
    let midnight = today().and_time(chrono::NaiveTime::MIN);
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .map_or_else(|| midnight.and_utc(), |d| d.with_timezone(&Utc))
}

fn priority_rank(priority: &str) -> usize {
    PRIORITY_ORDER
        .iter()
        .position(|p| *p == priority)
        .unwrap_or(PRIORITY_ORDER.len())
}

fn project_rank(project: &str, order: &[String]) -> usize {
    let wanted = project.to_lowercase();
    order
        .iter()
        .position(|n| n.to_lowercase() == wanted)
        .unwrap_or(order.len())
}

/// Names each rank key, in order, for `next --json`'s "rule".
const RANK_RULES: [&str; 5] = ["in_progress", "priority", "next_order", "due", "oldest"];

#[derive(PartialEq, PartialOrd)]
struct Rank {
    group: usize,
    priority: usize,
    project: usize,
    due: String,
    time: f64,
}

fn rank(task: &Task, order: &[String]) -> Rank {
    let group = STATUS_ORDER
        .iter()
        .position(|s| *s == task.status)
        .unwrap_or(STATUS_ORDER.len());
    if task.status == TODO {
        let due = if task.due.is_empty() {
            "9999-99-99".to_string()
        } else {
            task.due.clone()
        };
        return Rank {
            group,
            priority: priority_rank(&task.priority),
            project: project_rank(&task.project, order),
            due,
            time: iso_epoch(&task.created).unwrap_or(0.0),
        };
    }
    Rank {
        group,
        priority: 0,
        project: 0,
        due: String::new(),
        time: -iso_epoch(&task.last_edited).unwrap_or(0.0),
    }
}

pub fn open_tasks(client: &Client, cfg: &Config) -> Result<Vec<Task>> {
    let mut clauses: Vec<Value> = STATUS_ORDER
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| json!({"property": "Status", "select": {"equals": s}}))
        .collect();
    clauses.push(json!({"property": "Status", "select": {"is_empty": true}}));
    let mut tasks: Vec<Task> = query(client, cfg, &json!({"or": clauses}))?
        .iter()
        .map(|p| parse_task(p, cfg))
        .collect();
    tasks.sort_by(|a, b| {
        rank(a, &cfg.next_order)
            .partial_cmp(&rank(b, &cfg.next_order))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(tasks)
}

fn deciding_rule(pick: &Task, runner_up: Option<&Task>, order: &[String]) -> &'static str {
    let Some(runner_up) = runner_up else {
        return "only";
    };
    if pick.status == IN_PROGRESS {
        return if runner_up.status == IN_PROGRESS {
            "latest_edit"
        } else {
            "in_progress"
        };
    }
    let (a, b) = (rank(pick, order), rank(runner_up, order));
    let differs = [
        a.group != b.group,
        a.priority != b.priority,
        a.project != b.project,
        a.due != b.due,
        a.time != b.time,
    ];
    differs
        .iter()
        .position(|d| *d)
        .map_or("oldest", |i| RANK_RULES[i])
}

/// `tasks` are in rank order. (pick, reason, rule)
pub fn recommend<'a>(
    tasks: &'a [Task],
    order: &[String],
    agent: bool,
) -> (Option<&'a Task>, String, &'static str) {
    let mut ready = tasks.iter().filter(|t| {
        if agent {
            t.status == TODO && !t.tags.iter().any(|g| g == HUMAN_ONLY)
        } else {
            t.status != BLOCKED && t.status != INBOX
        }
    });
    let Some(pick) = ready.next() else {
        return (None, "nothing open".into(), "");
    };
    let rule = deciding_rule(pick, ready.next(), order);
    if pick.status == IN_PROGRESS {
        let reason = "already in progress: finish it before starting new work";
        return (Some(pick), reason.into(), rule);
    }
    let mut reason = if pick.due.is_empty() {
        "oldest To Do; none has a due date".to_string()
    } else {
        format!("nearest due date ({})", pick.due)
    };
    if rule == "next_order" {
        reason = format!(
            "{} first at equal priority (next_order); {reason}",
            pick.project
        );
    }
    if !pick.priority.is_empty() {
        reason = format!("{} priority; {reason}", pick.priority);
    }
    (Some(pick), reason, rule)
}

fn is_uuid(s: &str) -> bool {
    let mut rest = s.as_bytes();
    for (i, len) in [8, 4, 4, 4, 12].into_iter().enumerate() {
        if i > 0 && rest.first() == Some(&b'-') {
            rest = &rest[1..];
        }
        if rest.len() < len
            || !rest[..len]
                .iter()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return false;
        }
        rest = &rest[len..];
    }
    rest.is_empty()
}

fn trailing_uuid(value: &str) -> Option<String> {
    let chars: Vec<char> = value.chars().collect();
    [36, 32].into_iter().find_map(|n| {
        let tail: String = chars[chars.len().saturating_sub(n)..].iter().collect();
        is_uuid(&tail).then(|| tail.replace('-', ""))
    })
}

fn page_id_from(reference: &str) -> Option<String> {
    let mut r = reference.trim().to_lowercase();
    if !r.contains("://") {
        if !r.contains('/') {
            return is_uuid(&r).then(|| r.replace('-', ""));
        }
        r = format!("https://{r}");
    }
    let after = r.split_once("://").map_or("", |(_, a)| a);
    let after = after.split('#').next().unwrap_or("");
    let (location, params) = after.split_once('?').unwrap_or((after, ""));
    let path = location.find('/').map_or("", |i| &location[i..]);
    // A database view URL names the open page in ?p=, not the path.
    params
        .split('&')
        .filter_map(|kv| kv.strip_prefix("p="))
        .chain([path.trim_end_matches('/')])
        .find_map(trailing_uuid)
}

/// `570` or `#570`.
fn task_number(reference: &str) -> Option<&str> {
    let r = reference.trim();
    let digits = r.strip_prefix('#').unwrap_or(r);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

fn by_number(client: &Client, cfg: &Config, digits: &str) -> Result<Value> {
    let trimmed = digits.trim_start_matches('0');
    let shown = if trimmed.is_empty() { "0" } else { trimmed };
    let missing = || Error::usage(format!("no task #{shown} on the board"));
    let number: i64 = digits.parse().map_err(|_| missing())?;
    let filter = json!({"property": "ID", "unique_id": {"equals": number}});
    query(client, cfg, &filter)?
        .into_iter()
        .next()
        .ok_or_else(missing)
}

pub fn resolve(client: &Client, cfg: &Config, reference: &str) -> Result<String> {
    if let Some(digits) = task_number(reference) {
        let page = by_number(client, cfg, digits)?;
        return Ok(text(&page["id"]).replace('-', ""));
    }
    page_id_from(reference).ok_or_else(|| {
        Error::usage(format!(
            "{} is not a task number, page URL or page UUID",
            zen_core::py::repr_str(reference)
        ))
    })
}

pub fn task_of(client: &Client, cfg: &Config, reference: &str) -> Result<Task> {
    let page = match task_number(reference) {
        Some(digits) => by_number(client, cfg, digits)?,
        None => {
            let id = resolve(client, cfg, reference)?;
            get_page(client, &id)?
        }
    };
    Ok(parse_task(&page, cfg))
}

fn get_page(client: &Client, id: &str) -> Result<Value> {
    client.request("GET", &format!("/pages/{id}"), None)
}

pub fn set_properties(client: &Client, cfg: &Config, id: &str, props: Value) -> Result<Task> {
    let body = json!({"properties": props});
    let page = client.request("PATCH", &format!("/pages/{id}"), Some(&body))?;
    Ok(parse_task(&page, cfg))
}

fn dated_paragraph(note: &str) -> Value {
    json!({
        "object": "block",
        "type": "paragraph",
        "paragraph": {"rich_text": [
            {"type": "text", "text": {"content": format!("{}:", today())}, "annotations": {"bold": true}},
            {"type": "text", "text": {"content": format!(" {note}")}},
        ]},
    })
}

fn append_block(client: &Client, id: &str, block: Value) -> Result<()> {
    let body = json!({"children": [block]});
    client.request("PATCH", &format!("/blocks/{id}/children"), Some(&body))?;
    Ok(())
}

pub fn append_note(client: &Client, id: &str, note: &str) -> Result<()> {
    append_block(client, id, dated_paragraph(note))
}

const MINE_SECTION: &str = "Your part (Human Only)";

/// 1 to 3 for a heading, else 0.
fn heading_level(block: &Value) -> u8 {
    match block["type"].as_str() {
        Some("heading_1") => 1,
        Some("heading_2") => 2,
        Some("heading_3") => 3,
        _ => 0,
    }
}

/// (block to append after, "Now" is missing); None without the section.
fn mine_spot(blocks: &[Value]) -> Option<(String, bool)> {
    let named = |b: &Value, title: &str| heading_level(b) > 0 && plain(b).trim() == title;
    let start = blocks.iter().position(|b| named(b, MINE_SECTION))?;
    let level = heading_level(&blocks[start]);
    let end = (start + 1..blocks.len())
        .find(|&i| (1..=level).contains(&heading_level(&blocks[i])))
        .unwrap_or(blocks.len());
    let now = (start + 1..end).find(|&i| named(&blocks[i], "Now"));
    let anchor = now.unwrap_or(start);
    let mut stop = (anchor + 1..end)
        .find(|&i| heading_level(&blocks[i]) > 0)
        .unwrap_or(end);
    while stop - 1 > anchor && blocks[stop - 1]["type"] == "divider" {
        stop -= 1;
    }
    Some((text(&blocks[stop - 1]["id"]).to_owned(), now.is_none()))
}

pub fn append_todo(client: &Client, id: &str, item: &str, mine: bool) -> Result<()> {
    let block = json!({
        "object": "block",
        "type": "to_do",
        "to_do": {"rich_text": [{"type": "text", "text": {"content": item}}], "checked": false},
    });
    let spot = if mine {
        mine_spot(&children(client, id)?)
    } else {
        None
    };
    let Some((after, make_now)) = spot else {
        return append_block(client, id, block);
    };
    let mut blocks = Vec::new();
    if make_now {
        let title = json!([{"type": "text", "text": {"content": "Now"}}]);
        blocks.push(
            json!({"object": "block", "type": "heading_3", "heading_3": {"rich_text": title}}),
        );
    }
    blocks.push(block);
    let body = json!({
        "children": blocks,
        "position": {"type": "after_block", "after_block": {"id": after}},
    });
    client.request("PATCH", &format!("/blocks/{id}/children"), Some(&body))?;
    Ok(())
}

pub fn conclude(client: &Client, cfg: &Config, id: &str, status: &str) -> Result<Task> {
    let props = json!({
        "Status": {"select": {"name": status}},
        "Conclusion Date": {"date": {"start": today().to_string()}},
    });
    set_properties(client, cfg, id, props)
}

fn children(client: &Client, id: &str) -> Result<Vec<Value>> {
    let mut blocks = Vec::new();
    let mut cursor = String::new();
    loop {
        let mut path = format!("/blocks/{id}/children?page_size=100");
        if !cursor.is_empty() {
            path += &format!("&start_cursor={cursor}");
        }
        let res = client.request("GET", &path, None)?;
        blocks.extend(arr(&res["results"]).iter().cloned());
        cursor = text(&res["next_cursor"]).into();
        if res["has_more"] != true || cursor.is_empty() {
            return Ok(blocks);
        }
    }
}

fn plain(block: &Value) -> String {
    let kind = text(&block["type"]);
    arr(&block[kind]["rich_text"])
        .iter()
        .map(|t| match text(&t["plain_text"]) {
            "" => text(&t["text"]["content"]),
            p => p,
        })
        .collect()
}

/// The leading `YYYY-MM-DD` of an ISO stamp.
fn day_of(iso: &str) -> Option<NaiveDate> {
    let day = iso.get(..10).unwrap_or(iso);
    if day.len() != 10 {
        return None;
    }
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

pub struct Checklist {
    pub id: Option<i64>,
    pub open: usize,
    pub oldest_days: Option<i64>,
    checked: String,
}

impl Checklist {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "open": self.open,
            "oldest_days": self.oldest_days,
            "checked": self.checked,
        })
    }
}

fn open_items(blocks: &[Value]) -> impl Iterator<Item = &Value> {
    blocks
        .iter()
        .filter(|b| b["type"] == "to_do" && b["to_do"]["checked"] != true)
}

pub fn checklist_item(
    client: &Client,
    cfg: &Config,
    id: &str,
    item: &str,
    check: bool,
    mine: bool,
) -> Result<Checklist> {
    let mut checked = String::new();
    if check {
        let blocks = children(client, id)?;
        let found = open_items(&blocks)
            .find(|b| plain(b).starts_with(item))
            .ok_or_else(|| {
                Error::usage(format!(
                    "no open item starting with {}",
                    zen_core::py::repr_str(item)
                ))
            })?;
        checked = plain(found);
        let path = format!("/blocks/{}", text(&found["id"]));
        client.request("PATCH", &path, Some(&json!({"to_do": {"checked": true}})))?;
    } else {
        append_todo(client, id, item, mine)?;
    }
    let task = parse_task(&get_page(client, id)?, cfg);
    let blocks = children(client, id)?;
    let items: Vec<&Value> = open_items(&blocks).collect();
    let oldest = items
        .iter()
        .filter_map(|b| day_of(text(&b["created_time"])))
        .min()
        .map(|d| (today() - d).num_days());
    Ok(Checklist {
        id: task.id,
        open: items.len(),
        oldest_days: oldest,
        checked,
    })
}

/// Newest dated note, or checklist item added, so a live checklist isn't stale.
fn newest_note(blocks: &[Value]) -> Option<NaiveDate> {
    blocks
        .iter()
        .filter_map(|b| match text(&b["type"]) {
            "paragraph" => {
                let body = plain(b);
                (body.as_bytes().get(10) == Some(&b':'))
                    .then(|| day_of(&body))
                    .flatten()
            }
            "to_do" => day_of(text(&b["created_time"])),
            _ => None,
        })
        .max()
}

/// (task, newest note date or "", age in days), oldest first.
pub fn stale_tasks(
    client: &Client,
    cfg: &Config,
    days: i64,
    day: NaiveDate,
) -> Result<Vec<(Task, String, i64)>> {
    let clauses: Vec<Value> = STALE_STATUSES
        .iter()
        .map(|s| json!({"property": "Status", "select": {"equals": s}}))
        .collect();
    let mut out = Vec::new();
    for page in query(client, cfg, &json!({"or": clauses}))? {
        let task = parse_task(&page, cfg);
        let created = day_of(&task.created).unwrap_or(day);
        // A note can't predate the page, so a young page can't be stale.
        if (day - created).num_days() < days {
            continue;
        }
        let note = newest_note(&children(client, &task.page_id)?);
        let age = (day - note.unwrap_or(created)).num_days();
        if age >= days {
            let note = note.map_or_else(String::new, |d| d.to_string());
            out.push((task, note, age));
        }
    }
    out.sort_by_key(|row| -row.2);
    Ok(out)
}

/// Option name for `value`; "" clears. High is the user's to set.
pub fn agent_priority(value: &str) -> Result<&'static str> {
    match value.trim().to_lowercase().as_str() {
        "high" => Err(Error::usage("High is the user's; set it in Notion")),
        "none" => Ok(""),
        "low" => Ok("Low"),
        "medium" => Ok("Medium"),
        _ => Err(Error::usage(format!(
            "priority must be low, medium or none: {}",
            zen_core::py::repr_str(value)
        ))),
    }
}

fn relation(ids: &[String]) -> Value {
    let mut unique: Vec<&String> = Vec::new();
    for id in ids {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    json!({"relation": unique.iter().map(|i| json!({"id": i})).collect::<Vec<_>>()})
}

pub fn set_priority(client: &Client, cfg: &Config, id: &str, value: &str) -> Result<Task> {
    let name = agent_priority(value)?;
    let current = parse_task(&get_page(client, id)?, cfg);
    if current.priority == HIGH {
        let num = current.id.map_or_else(|| "None".into(), |i| i.to_string());
        return Err(Error::usage(format!(
            "#{num} is High: only the user changes it in Notion"
        )));
    }
    let select = if name.is_empty() {
        Value::Null
    } else {
        json!({"name": name})
    };
    set_properties(client, cfg, id, json!({"Priority": {"select": select}}))
}

pub fn relate(client: &Client, cfg: &Config, id: &str, others: Vec<String>) -> Result<Task> {
    let page = get_page(client, id)?;
    if page["properties"]["Related Tasks"]["has_more"] == true {
        return Err(Error::api("too many Related Tasks to read; link in Notion"));
    }
    let mut union = parse_task(&page, cfg).related;
    union.extend(others.into_iter().filter(|o| o != id));
    set_properties(client, cfg, id, json!({"Related Tasks": relation(&union)}))
}

#[derive(Clone, Default)]
pub struct NewTask {
    pub title: String,
    pub project: String,
    pub inbox: bool,
    pub human_only: bool,
    pub human_approval: bool,
    pub priority: String,
    pub related: Vec<String>,
    pub paragraphs: Vec<String>,
}

pub fn add_task(client: &Client, cfg: &Config, new: &NewTask) -> Result<Task> {
    let name = if new.priority.is_empty() {
        ""
    } else {
        agent_priority(&new.priority)?
    };
    let links = new
        .related
        .iter()
        .map(|r| resolve(client, cfg, r))
        .collect::<Result<Vec<_>>>()?;
    let mut props = Map::new();
    props.insert(
        "Write a task".into(),
        json!({"title": [{"type": "text", "text": {"content": new.title}}]}),
    );
    props.insert(
        "☢️ Projeto".into(),
        json!({"relation": [{"id": cfg.project_id(&new.project)?}]}),
    );
    if !new.inbox {
        props.insert("Status".into(), json!({"select": {"name": TODO}}));
    }
    let tags: Vec<Value> = [
        (HUMAN_ONLY, new.human_only),
        (HUMAN_APPROVAL, new.human_approval),
    ]
    .iter()
    .filter(|(_, on)| *on)
    .map(|(n, _)| json!({"name": n}))
    .collect();
    if !tags.is_empty() {
        props.insert("Tags".into(), json!({"multi_select": tags}));
    }
    if !name.is_empty() {
        props.insert("Priority".into(), json!({"select": {"name": name}}));
    }
    if !links.is_empty() {
        props.insert("Related Tasks".into(), relation(&links));
    }
    let mut body = json!({
        "parent": {"type": "data_source_id", "data_source_id": cfg.data_source},
        "properties": props,
    });
    if !new.paragraphs.is_empty() {
        body["children"] = new.paragraphs.iter().map(|p| dated_paragraph(p)).collect();
    }
    let task = parse_task(&client.request("POST", "/pages", Some(&body))?, cfg);
    if task.id.is_none() {
        return Err(Error::api(format!(
            "created {} but the response has no ID",
            task.url
        )));
    }
    Ok(task)
}

struct ProjectCount {
    project: String,
    open: usize,
    opened: usize,
    closed: usize,
}

pub struct Counts {
    open: usize,
    opened: usize,
    closed: usize,
    proposals: Option<usize>,
    asked: Option<usize>,
    projects: Vec<ProjectCount>,
}

impl Counts {
    pub fn block(&self) -> String {
        let waiting = match self.proposals {
            None => "proposals ?".to_string(),
            Some(n) => format!("proposals waiting {n}"),
        };
        let mut head = format!(
            "open {} · today +{} −{} · {waiting}",
            self.open, self.opened, self.closed
        );
        if let Some(asked) = self.asked {
            head += &format!(" · made on your words {asked}");
        }
        for p in &self.projects {
            head += &format!(
                "\n  {:<12}{:>5}   +{} −{}",
                p.project, p.open, p.opened, p.closed
            );
        }
        head
    }

    pub fn to_json(&self) -> Value {
        json!({
            "open": self.open,
            "opened": self.opened,
            "closed": self.closed,
            "proposals": self.proposals,
            "asked": self.asked,
            "projects": self.projects.iter().map(|p| json!({
                "project": p.project,
                "open": p.open,
                "opened": p.opened,
                "closed": p.closed,
            })).collect::<Vec<_>>(),
        })
    }
}

fn row<'a>(rows: &'a mut Vec<ProjectCount>, project: &str) -> &'a mut ProjectCount {
    let at = rows
        .iter()
        .position(|r| r.project == project)
        .unwrap_or_else(|| {
            rows.push(ProjectCount {
                project: project.into(),
                open: 0,
                opened: 0,
                closed: 0,
            });
            rows.len() - 1
        });
    &mut rows[at]
}

pub fn board_counts(client: &Client, cfg: &Config, tasks: &[Task]) -> Result<Counts> {
    let mut rows = Vec::new();
    for task in tasks {
        row(&mut rows, &task.project).open += 1;
    }
    let since = local_midnight()
        .with_timezone(&Local)
        .to_rfc3339_opts(SecondsFormat::Secs, false);
    let created = json!({"timestamp": "created_time", "created_time": {"on_or_after": since}});
    let opened: Vec<Task> = query(client, cfg, &created)?
        .iter()
        .map(|p| parse_task(p, cfg))
        .collect();
    for task in &opened {
        row(&mut rows, &task.project).opened += 1;
    }
    let concluded = json!({"property": "Conclusion Date", "date": {"equals": today().to_string()}});
    let closed: Vec<Task> = query(client, cfg, &concluded)?
        .iter()
        .map(|p| parse_task(p, cfg))
        .filter(|t| t.status == DONE || t.status == WONT_DO)
        .collect();
    for task in &closed {
        row(&mut rows, &task.project).closed += 1;
    }
    let (waiting, asked) = super::proposals::stored_counts();
    rows.sort_by(|a, b| b.open.cmp(&a.open).then_with(|| a.project.cmp(&b.project)));
    Ok(Counts {
        open: tasks.len(),
        opened: opened.len(),
        closed: closed.len(),
        proposals: waiting,
        asked,
        projects: rows,
    })
}
