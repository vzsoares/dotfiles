//! The few jq semantics the shell tools relied on, so output stays identical.

use serde_json::{Map, Value};

pub fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// jq `a * b`: objects merge recursively, anything else on the right wins.
pub fn merge(a: &mut Value, b: Value) {
    match (a, b) {
        (Value::Object(left), Value::Object(right)) => merge_objects(left, right),
        (slot, b) => *slot = b,
    }
}

fn merge_objects(left: &mut Map<String, Value>, right: Map<String, Value>) {
    for (k, v) in right {
        match left.get_mut(&k) {
            Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
            _ => {
                left.insert(k, v);
            }
        }
    }
}

/// jq `getpath(key | split("."))`: `Ok(None)` for null or missing; "" is the root.
pub fn get_path<'a>(root: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    let mut cur = root;
    for part in key.split('.').filter(|_| !key.is_empty()) {
        cur = match cur {
            Value::Null => return Ok(None),
            Value::Object(m) => match m.get(part) {
                Some(v) => v,
                None => return Ok(None),
            },
            other => {
                return Err(format!(
                    "Cannot index {} with string \"{part}\"",
                    type_name(other)
                ));
            }
        };
    }
    Ok((!cur.is_null()).then_some(cur))
}

/// jq's default (2-space) pretty output.
pub fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// One value as `jq -r` prints it: strings raw, everything else pretty JSON.
pub fn raw(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => pretty(other),
    }
}

/// jq `tostring`.
pub fn tostring(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// jq `@sh` on one value.
pub fn sh(v: &Value) -> Result<String, String> {
    match v {
        Value::String(s) => Ok(format!("'{}'", s.replace('\'', "'\\''"))),
        Value::Array(_) | Value::Object(_) => {
            Err(format!("{} can not be escaped for shell", type_name(v)))
        }
        other => Ok(other.to_string()),
    }
}

/// jq `.[]`: array items or object values.
pub fn iter(v: &Value) -> Result<Vec<&Value>, String> {
    match v {
        Value::Array(a) => Ok(a.iter().collect()),
        Value::Object(m) => Ok(m.values().collect()),
        other => Err(format!("Cannot iterate over {}", type_name(other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_is_recursive_and_keeps_left_key_order() {
        let mut a = json!({"b": 1, "a": {"x": 1, "y": [1]}});
        merge(&mut a, json!({"a": {"z": 2, "x": 3}, "c": null}));
        assert_eq!(
            serde_json::to_string(&a).unwrap_or_default(),
            r#"{"b":1,"a":{"x":3,"y":[1],"z":2},"c":null}"#
        );
    }

    #[test]
    fn get_path_errors_like_jq() {
        let v = json!({"a": {"b": false}, "s": "x", "l": [1]});
        assert_eq!(get_path(&v, "a.b"), Ok(Some(&json!(false))));
        assert_eq!(get_path(&v, "a.missing.deeper"), Ok(None));
        assert_eq!(get_path(&v, ""), Ok(Some(&v)));
        assert_eq!(
            get_path(&v, "s.x"),
            Err("Cannot index string with string \"x\"".into())
        );
        assert_eq!(
            get_path(&v, "l.0"),
            Err("Cannot index array with string \"0\"".into())
        );
    }

    #[test]
    fn sh_quotes_strings_only() {
        assert_eq!(sh(&json!("it's")), Ok("'it'\\''s'".into()));
        assert_eq!(sh(&json!(10)), Ok("10".into()));
        assert!(sh(&json!([1])).is_err());
    }
}
