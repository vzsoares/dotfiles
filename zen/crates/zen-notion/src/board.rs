//! The vault's board config and one task page.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use zen_core::vault;

use crate::{Client, Error, Result, arr, obj, text};

/// `config/` in the vault.
pub fn vault_config_dir() -> Result<PathBuf> {
    vault::path()
        .map(|v| v.join("config"))
        .map_err(Error::config)
}

fn read_json(path: &Path) -> Result<Map<String, Value>> {
    let fail = |e: String| Error::config(format!("cannot read {}: {e}", path.display()));
    let raw = fs::read_to_string(path).map_err(|e| fail(e.to_string()))?;
    let value: Value = serde_json::from_str(&raw).map_err(|e| fail(e.to_string()))?;
    Ok(obj(&value))
}

/// `config/zen-flow.json`. Pairs keep the file's order.
pub struct Config {
    pub data_source: String,
    /// name, page id without dashes
    pub projects: Vec<(String, String)>,
    /// agent group key, project name
    pub groups: Vec<(String, String)>,
    pub next_order: Vec<String>,
    /// name, display tag
    pub tags: Vec<(String, String)>,
}

/// Later entries win, as in a dict.
fn put(pairs: &mut Vec<(String, String)>, key: String, value: String) {
    match pairs.iter_mut().find(|(k, _)| *k == key) {
        Some(pair) => pair.1 = value,
        None => pairs.push((key, value)),
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = vault_config_dir()?.join("zen-flow.json");
        let raw = read_json(&path)?;
        let raw = Value::Object(raw);
        let source = text(&raw["board"]["tasks_data_source"]);
        let source = source.strip_prefix("collection://").unwrap_or(source);
        if source.is_empty() {
            return Err(Error::config(format!(
                "no board.tasks_data_source in {}",
                path.display()
            )));
        }
        let mut projects = Vec::new();
        let mut tags = Vec::new();
        for p in arr(&raw["projects"]) {
            let name = text(&p["name"]);
            let page = text(&p["page_id"]);
            if !name.is_empty() && !page.is_empty() {
                put(&mut projects, name.into(), page.replace('-', ""));
            }
            let tag = text(&p["tag"]);
            if !name.is_empty() && !tag.is_empty() {
                put(&mut tags, name.into(), tag.into());
            }
        }
        let groups: Vec<(String, String)> = obj(&raw["agent_groups"])
            .iter()
            .filter(|(_, v)| !text(v).is_empty())
            .map(|(k, v)| (k.clone(), text(v).to_string()))
            .collect();
        let next_order = arr(&raw["next_order"])
            .iter()
            .map(text)
            .filter(|n| !n.is_empty())
            .map(|n| {
                if projects.iter().any(|(p, _)| p == n) {
                    return n.to_string();
                }
                let key = n.to_lowercase();
                groups
                    .iter()
                    .rev()
                    .find(|(k, _)| k.to_lowercase() == key)
                    .map_or_else(|| n.to_string(), |(_, v)| v.clone())
            })
            .collect();
        Ok(Self {
            data_source: source.to_string(),
            projects,
            groups,
            next_order,
            tags,
        })
    }

    pub fn project_name(&self, page_id: &str) -> &str {
        let bare = page_id.replace('-', "");
        self.projects
            .iter()
            .find(|(_, p)| *p == bare)
            .map_or("?", |(n, _)| n)
    }

    pub fn project_id(&self, name: &str) -> Result<&str> {
        let wanted = name.to_lowercase();
        let group = self
            .groups
            .iter()
            .rev()
            .find(|(k, _)| k.to_lowercase() == wanted)
            .map(|(_, v)| v.to_lowercase())
            .unwrap_or_default();
        for key in [&wanted, &group] {
            if let Some((_, page)) = self.projects.iter().find(|(p, _)| p.to_lowercase() == *key) {
                return Ok(page);
            }
        }
        let mut valid: Vec<&str> = self
            .projects
            .iter()
            .chain(&self.groups)
            .map(|(n, _)| n.as_str())
            .collect();
        valid.sort_by_key(|n| (n.to_lowercase(), n.to_string()));
        valid.dedup();
        Err(Error::usage(format!(
            "unknown project {}; valid: {}",
            zen_core::py::repr_str(name),
            valid.join(", ")
        )))
    }
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: Option<i64>,
    pub title: String,
    pub status: String,
    pub project: String,
    pub tags: Vec<String>,
    pub priority: String,
    /// page ids without dashes
    pub related: Vec<String>,
    pub due: String,
    pub last_edited: String,
    pub created: String,
    pub url: String,
    pub page_id: String,
}

impl Task {
    pub fn line(&self) -> String {
        let num = self.id.map_or_else(|| "#?".into(), |i| format!("#{i}"));
        let due = if self.due.is_empty() {
            String::new()
        } else {
            format!("  (due {})", self.due)
        };
        let prio = if self.priority.is_empty() {
            String::new()
        } else {
            format!("  [{}]", self.priority)
        };
        let status = if self.status.is_empty() {
            "Inbox"
        } else {
            &self.status
        };
        format!(
            "{num}  {status}  {}{prio}  {}{due}",
            self.project, self.title
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "status": if self.status.is_empty() { "Inbox" } else { &self.status },
            "project": self.project,
            "tags": self.tags,
            "priority": (!self.priority.is_empty()).then_some(&self.priority),
            "related": self.related,
            "due": self.due,
            "last_edited": self.last_edited,
            "url": self.url,
        })
    }
}

pub fn relation_ids(prop: &Value) -> Vec<String> {
    arr(&prop["relation"])
        .iter()
        .map(|r| text(&r["id"]))
        .filter(|i| !i.is_empty())
        .map(|i| i.replace('-', ""))
        .collect()
}

pub fn parse_task(page: &Value, cfg: &Config) -> Task {
    let props = &page["properties"];
    let title = arr(&props["Write a task"]["title"])
        .iter()
        .map(|t| text(&t["plain_text"]))
        .collect();
    let relation = arr(&props["☢️ Projeto"]["relation"]);
    let project = relation
        .first()
        .map_or("-", |r| cfg.project_name(text(&r["id"])));
    Task {
        id: props["ID"]["unique_id"]["number"].as_i64(),
        title,
        status: text(&props["Status"]["select"]["name"]).into(),
        project: project.into(),
        tags: arr(&props["Tags"]["multi_select"])
            .iter()
            .map(|t| text(&t["name"]).into())
            .collect(),
        priority: text(&props["Priority"]["select"]["name"]).into(),
        related: relation_ids(&props["Related Tasks"]),
        due: text(&props["Due Date"]["date"]["start"])
            .chars()
            .take(10)
            .collect(),
        last_edited: text(&page["last_edited_time"]).into(),
        created: text(&page["created_time"]).into(),
        url: text(&page["url"]).into(),
        page_id: text(&page["id"]).into(),
    }
}

/// Every page of a data source query.
pub fn query(client: &Client, cfg: &Config, filter: &Value) -> Result<Vec<Value>> {
    let mut pages = Vec::new();
    let mut cursor = String::new();
    loop {
        let mut body = json!({"filter": filter, "page_size": 100});
        if !cursor.is_empty() {
            body["start_cursor"] = json!(cursor);
        }
        let path = format!("/data_sources/{}/query", cfg.data_source);
        let res = client.request("POST", &path, Some(&body))?;
        pages.extend(arr(&res["results"]).iter().cloned());
        cursor = text(&res["next_cursor"]).into();
        if res["has_more"] != true || cursor.is_empty() {
            return Ok(pages);
        }
    }
}
