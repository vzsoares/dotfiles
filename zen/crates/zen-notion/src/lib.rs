//! Notion over blocking REST: the token, the vault's board config and the
//! task model (port of the client half of scripts/board.py).

mod board;
mod http;

pub use board::{Config, Task, parse_task, query, relation_ids, vault_config_dir};
pub use http::{Client, api_base, load_token};

use serde_json::{Map, Value};

/// Exit codes: 1 API or network, 2 bad usage or not found, 3 token or config.
#[derive(Debug)]
pub struct Error {
    pub code: i32,
    pub msg: String,
}

impl Error {
    pub fn api(msg: impl Into<String>) -> Self {
        Self {
            code: 1,
            msg: msg.into(),
        }
    }

    pub fn usage(msg: impl Into<String>) -> Self {
        Self {
            code: 2,
            msg: msg.into(),
        }
    }

    pub fn config(msg: impl Into<String>) -> Self {
        Self {
            code: 3,
            msg: msg.into(),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// `value[key]` as an object; anything else is empty.
pub fn obj(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

pub fn arr(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
