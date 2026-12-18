//! `zen-telemetry hook`: one PostToolUse/PostToolUseFailure payload into
//! tool_calls. Every failure is silent: the hook never breaks or slows a
//! tool call. Missing tables are left alone (no DDL here).

use std::path::Path;

use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

use super::Now;
use super::call::{Call, effort_string, insert_hook, len_i64, short_host, stamp};

/// A null where Go would leave the zero value.
pub fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// A raw JSON value, `null` kept as the text `null` like Go's RawMessage.
pub fn raw<'de, D>(d: D) -> Result<Option<Box<RawValue>>, D::Error>
where
    D: Deserializer<'de>,
{
    Box::<RawValue>::deserialize(d).map(Some)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Payload {
    #[serde(deserialize_with = "nullable")]
    session_id: String,
    #[serde(deserialize_with = "nullable")]
    cwd: String,
    #[serde(deserialize_with = "nullable")]
    permission_mode: String,
    #[serde(rename = "hook_event_name", deserialize_with = "nullable")]
    event: String,
    #[serde(deserialize_with = "nullable")]
    tool_name: String,
    #[serde(deserialize_with = "raw")]
    tool_input: Option<Box<RawValue>>,
    #[serde(deserialize_with = "raw")]
    tool_response: Option<Box<RawValue>>,
    #[serde(deserialize_with = "nullable")]
    tool_use_id: String,
    duration_ms: Option<i64>,
    #[serde(deserialize_with = "nullable")]
    agent_id: String,
    #[serde(deserialize_with = "nullable")]
    agent_type: String,
    #[serde(deserialize_with = "nullable")]
    prompt_id: String,
    #[serde(deserialize_with = "raw")]
    effort: Option<Box<RawValue>>,
    #[serde(deserialize_with = "nullable")]
    error: String,
    #[serde(deserialize_with = "nullable")]
    is_interrupt: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Interrupted {
    #[serde(deserialize_with = "nullable")]
    interrupted: bool,
}

pub fn run(raw: &[u8], home: &Path, now: Now) {
    let am = std::env::var("AGENT_MANAGER_SESSION_ID").unwrap_or_default();
    if am.is_empty() {
        return;
    }
    let Some(c) = call_from_hook(raw, &am, &now) else {
        return;
    };
    let Ok(path) = zen_flowdb::path(home) else {
        return;
    };
    let Ok(conn) = zen_flowdb::open(&path, 1000) else {
        return;
    };
    let _ = insert_hook(&conn, &c);
}

fn call_from_hook(raw: &[u8], am: &str, now: &Now) -> Option<Call> {
    let p: Payload = serde_json::from_slice(raw).ok()?;
    if p.session_id.is_empty() || p.tool_use_id.is_empty() || p.tool_name.is_empty() {
        return None;
    }
    let failed = p.event == "PostToolUseFailure";
    let response = p.tool_response.as_deref().map_or("", RawValue::get);
    let interrupted = p.is_interrupt
        || serde_json::from_str::<Interrupted>(response).is_ok_and(|r| r.interrupted);
    let mut c = Call {
        session_id: p.session_id,
        tool_use_id: p.tool_use_id,
        am_session: am.to_owned(),
        agent_id: p.agent_id,
        agent_type: p.agent_type,
        prompt_id: p.prompt_id,
        host: short_host(),
        cwd: p.cwd,
        effort: effort_string(p.effort.as_deref()),
        permission_mode: p.permission_mode,
        ts: stamp(now),
        duration_ms: p.duration_ms,
        tool: p.tool_name,
        out_bytes: len_i64(response.len()),
        interrupted,
        source: "hook",
        ..Call::default()
    };
    c.describe(p.tool_input.as_deref(), failed, &p.error);
    Some(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    fn now() -> Now {
        DateTime::parse_from_rfc3339("2026-11-10T12:00:00Z").unwrap_or_default()
    }

    #[test]
    fn payload_to_call() {
        let raw = br#"{"session_id":"s","tool_use_id":"t","tool_name":"Bash","hook_event_name":"PostToolUseFailure",
            "tool_input":{"command":"ls"},"tool_response":null,"error":"Exit code 2","duration_ms":12,
            "effort":{"level":"high"},"cwd":null,"is_interrupt":null}"#;
        let c = call_from_hook(raw, "am1", &now());
        let Some(c) = c else { panic!("no call") };
        assert_eq!(
            c.out_bytes, 4,
            "a null response counts as the 4 bytes of null"
        );
        assert_eq!(
            (c.exit_code, c.ok, c.duration_ms),
            (Some(2), false, Some(12))
        );
        assert_eq!(
            (c.effort.as_str(), c.ts.as_str()),
            ("high", "2026-11-10T12:00:00.000Z")
        );
        let interrupted = br#"{"session_id":"s","tool_use_id":"t","tool_name":"Read","tool_response":{"interrupted":true}}"#;
        assert!(call_from_hook(interrupted, "am1", &now()).is_some_and(|c| c.interrupted && c.ok));
    }

    #[test]
    fn rejects_like_go() {
        for bad in [
            &br#"{"session_id":"s","tool_name":"Bash"}"#[..],
            br#"{"session_id":"s","tool_use_id":"t","tool_name":5}"#,
            br#"{"session_id":"s","tool_use_id":"t","tool_name":"Bash","duration_ms":1.5}"#,
            b"not json",
        ] {
            assert!(call_from_hook(bad, "am1", &now()).is_none());
        }
    }
}
