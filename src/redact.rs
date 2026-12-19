//! Best-effort secret redaction applied BEFORE anything is persisted (contract §5, A-11).
//! This is a defence in depth, not a guarantee that no secret is stored.
use serde_json::Value;

const MIN_SECRET: usize = 8;

/// Characters inside a prefix-recognized token. `=`, `/`, `+`, `:` delimit (so `AWS=AKIA...` is found).
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// Bearer credentials may be base64-ish.
fn is_bearer_char(c: char) -> bool {
    is_token_char(c) || matches!(c, '/' | '+' | '=' | '~')
}

/// Prefix-recognized tokens: (prefix, minimum length of the rest).
const PREFIXES: &[(&str, usize)] = &[
    ("AKIA", 12), ("ASIA", 12), ("ghp_", 16), ("gho_", 16), ("ghu_", 16), ("ghs_", 16), ("github_pat_", 16),
    ("sk-ant-", 10), ("sk-", 16), ("xoxb-", 10), ("xoxp-", 10), ("AIza", 20), ("glpat-", 12), ("npm_", 20),
];
const SECRET_WORDS: &[&str] = &["secret", "token", "password", "passwd", "api_key", "apikey", "api-key", "private_key", "credential", "auth"];

/// Returns the scrubbed text and the number of redactions.
pub fn scrub(input: &str) -> (String, usize) {
    let mut count = 0;
    // PEM blocks
    let mut text = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(i) = rest.find("-----BEGIN ") {
        let (head, tail) = rest.split_at(i);
        text.push_str(head);
        match tail.find("-----END ").and_then(|e| tail[e..].find("-----\n").map(|x| e + x + 6).or(Some(tail.len()))) {
            Some(end) if tail[..end.min(tail.len())].contains("PRIVATE KEY") => {
                text.push_str("[REDACTED:private-key]");
                count += 1;
                rest = &tail[end.min(tail.len())..];
            }
            _ => {
                text.push_str("-----BEGIN ");
                rest = &tail["-----BEGIN ".len()..];
            }
        }
    }
    text.push_str(rest);

    let mut out = String::with_capacity(text.len());
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (pos, c) = chars[i];
        // token start only at a boundary
        let boundary = i == 0 || !is_token_char(chars[i - 1].1);
        if boundary && is_token_char(c) {
            let mut j = i;
            while j < chars.len() && is_token_char(chars[j].1) {
                j += 1;
            }
            let end = chars.get(j).map_or(text.len(), |x| x.0);
            let word = &text[pos..end];
            if PREFIXES.iter().any(|(p, n)| word.starts_with(p) && word.len() >= p.len() + n) {
                out.push_str("[REDACTED:token]");
                count += 1;
                i = j;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }

    // `Bearer <token>` and `name = value` / `name: value` with secret-like names
    let out = redact_bearer(&out, &mut count);
    (redact_assignments(&out, &mut count), count)
}

fn redact_bearer(s: &str, count: &mut usize) -> String {
    let lower = s.to_ascii_lowercase();
    let mut out = String::new();
    let mut last = 0;
    let mut from = 0;
    while let Some(i) = lower[from..].find("bearer ") {
        let start = from + i + 7;
        let len = s[start..].chars().take_while(|c| is_bearer_char(*c)).map(char::len_utf8).sum::<usize>();
        if len >= MIN_SECRET {
            out.push_str(&s[last..start]);
            out.push_str("[REDACTED:token]");
            *count += 1;
            last = start + len;
        }
        from = start + len.max(1);
    }
    out.push_str(&s[last..]);
    out
}

fn redact_assignments(s: &str, count: &mut usize) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let mut done = false;
        if let Some(sep) = line.find(['=', ':']) {
            let key = &lower[..sep];
            if SECRET_WORDS.iter().any(|w| key.contains(w)) && key.len() <= 60 && !key.contains(' ') || SECRET_WORDS.iter().any(|w| key.trim().ends_with(w)) && key.len() <= 60 {
                let value = line[sep + 1..].trim();
                let value_clean = value.trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';');
                if value_clean.len() >= MIN_SECRET && !value_clean.starts_with("[REDACTED") && !value_clean.contains(' ') {
                    out.push_str(&line[..=sep]);
                    out.push_str(" [REDACTED:secret]");
                    if line.ends_with('\n') {
                        out.push('\n');
                    }
                    *count += 1;
                    done = true;
                }
            }
        }
        if !done {
            out.push_str(&redact_inline_assignments(line, count));
        }
    }
    out
}

const SKIP_KEYS: &[&str] = &["path", "rel_path", "file_path", "filePath", "cwd", "kind", "tool_name", "tool_family", "provider", "call_id", "tool_use_id", "native_item_id", "native_message_id", "turn_id", "native_session_id", "prompt_id", "operation", "write_kind", "status", "outcome", "hook_event_name", "source_mode", "move_path"];

/// Scrub every string leaf of a payload except identity/path fields; returns the number of redactions.
pub fn scrub_value(v: &mut Value, key: Option<&str>) -> usize {
    match v {
        Value::String(s) if !key.is_some_and(|k| SKIP_KEYS.contains(&k)) => {
            let (t, n) = scrub(s);
            if n > 0 {
                *s = t;
            }
            n
        }
        Value::Array(a) => a.iter_mut().map(|x| scrub_value(x, key)).sum(),
        Value::Object(o) => o.iter_mut().map(|(k, x)| scrub_value(x, Some(k.as_str()))).sum(),
        _ => 0,
    }
}

/// `NAME=value` chunks inside free text (shell commands, prose) whose NAME looks secret-bearing.
fn redact_inline_assignments(line: &str, count: &mut usize) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (chunk, tail) = rest.split_at(end);
        let ws_len = tail.len() - tail.trim_start().len();
        let (ws, next) = tail.split_at(ws_len);
        let mut replaced = false;
        if let Some(eq) = chunk.find('=') {
            let key = chunk[..eq].to_ascii_lowercase();
            let val = chunk[eq + 1..].trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';');
            if SECRET_WORDS.iter().any(|w| key.contains(w)) && val.len() >= MIN_SECRET && !val.starts_with("[REDACTED") {
                out.push_str(&chunk[..=eq]);
                out.push_str("[REDACTED:secret]");
                *count += 1;
                replaced = true;
            }
        }
        if !replaced {
            out.push_str(chunk);
        }
        out.push_str(ws);
        rest = next;
    }
    out
}
