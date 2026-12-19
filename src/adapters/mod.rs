//! Provider adapters: native record -> canonical event observations (contract §4).
pub mod claude;
pub mod codex;
pub mod hook;

use serde_json::Value;

pub const MAX_PROMPT: usize = 64 * 1024;
pub const MAX_ARTIFACT: usize = 256 * 1024;
pub const MAX_COMMAND: usize = 4 * 1024;

/// One normalized observation extracted from one source record.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub kind: &'static str,
    pub extraction_key: String,
    pub occurred_at: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    /// cwd recorded for this record (or carried from earlier records of the stream)
    pub cwd: Option<String>,
    pub events: Vec<NewEvent>,
    /// native record type seen but intentionally not imported (counted, never stored)
    pub skipped: Option<String>,
}

/// Bound a string at a char boundary; `true` when truncated (marked before hashing/storage).
pub fn bound(s: &str, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s.to_string(), false);
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

pub fn ev(kind: &'static str, key: impl Into<String>, at: Option<String>, payload: Value) -> NewEvent {
    NewEvent { kind, extraction_key: key.into(), occurred_at: at, payload }
}
