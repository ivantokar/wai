//! Historical search over retained evidence (issue #10 section 6): SQLite FTS5 plus ordinary metadata
//! filters, nothing else. No embeddings, no model, no file-system scan, no provider history reads.
//!
//! * The index is a derived projection of events that are already stored (and already redacted).
//!   It is built incrementally on demand, purged with its worktree (`clear` / `remove`), and never
//!   rebuilt from provider history.
//! * User text is never raw FTS syntax: every term or quoted phrase becomes a literal FTS string.
//! * Ranking is FTS5 `bm25` with a deterministic tie-break. It is lexical relevance only, not causal
//!   confidence, and an empty result is not proof that something never happened.
use crate::storage::Store;
use crate::{Error, Result};
use rusqlite::params_from_iter;
use rusqlite::types::Value as Sql;
use serde::Serialize;
use serde_json::Value;

pub const FIELDS: &[&str] = &["prompt", "agent", "command", "path", "patch"];
const MAX_TERMS: usize = 16;
const MAX_TERM_LEN: usize = 256;
const MAX_DOC: usize = 32 * 1024;
const BATCH: i64 = 2000;

/// Turn user text into a safe FTS5 expression: whitespace separates terms (implicit AND), double
/// quotes group a phrase. Everything is quoted, so `AND`, `NEAR`, `col:x`, `*`, `-` and friends are
/// ordinary text. Terms without any letter or digit are dropped (they cannot match a token).
pub fn fts_query(raw: &str) -> Result<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let flush = |cur: &mut String, terms: &mut Vec<String>| {
        let t: String = cur.chars().take(MAX_TERM_LEN).collect();
        if t.chars().any(char::is_alphanumeric) {
            terms.push(format!("\"{}\"", t.replace('"', "\"\"")));
        }
        cur.clear();
    };
    for c in raw.chars() {
        match c {
            '"' => {
                if quoted {
                    flush(&mut cur, &mut terms);
                }
                quoted = !quoted;
            }
            c if c.is_whitespace() && !quoted => flush(&mut cur, &mut terms),
            c if c.is_control() => cur.push(' '),
            c => cur.push(c),
        }
    }
    flush(&mut cur, &mut terms);
    if terms.is_empty() {
        return Err(Error::Invalid("search needs at least one term containing a letter or digit".into()));
    }
    terms.truncate(MAX_TERMS);
    Ok(terms.join(" "))
}

#[derive(Debug, Default, Clone)]
pub struct Query {
    pub text: String,
    pub provider: Option<String>,
    pub session: Option<String>,
    /// repository-relative path; matches that file or anything below that directory
    pub file: Option<String>,
    pub field: Option<String>,
    /// inclusive lower / upper bound on occurrence time, `YYYY-MM-DD` or a full UTC timestamp
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hit {
    pub event_key: String,
    pub worktree_id: String,
    pub field: String,
    pub provider: Option<String>,
    pub session: Option<String>,
    pub path: Option<String>,
    pub occurred_at: Option<String>,
    pub snippet: String,
    pub rank: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Coverage {
    pub retained_events: i64,
    pub indexed_events: i64,
    /// retained events not yet searchable (`indexed < retained`): results may be incomplete
    pub pending_events: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub offset: usize,
    pub limit: usize,
    /// more matches exist beyond this page
    pub more: bool,
    pub coverage: Coverage,
    /// matches excluded by a date filter because the event has no known occurrence time
    pub unknown_time_excluded: i64,
}

fn text_of(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.trim().is_empty()).map(|s| s.chars().take(MAX_DOC).collect())
}

struct Doc {
    field: &'static str,
    path: Option<String>,
    text: String,
}

/// Searchable documents of one event. Only permitted, already-redacted retained text; never raw
/// native payloads, environments or unrelated file content.
fn documents(kind: &str, p: &Value) -> Vec<Doc> {
    let mut out = Vec::new();
    match kind {
        "message.user" => out.extend(text_of(&p["text"]).map(|text| Doc { field: "prompt", path: None, text })),
        "message.agent" => out.extend(text_of(&p["text"]).map(|text| Doc { field: "agent", path: None, text })),
        "command.requested" | "command.completed" => out.extend(text_of(&p["command"]).map(|text| Doc { field: "command", path: None, text })),
        "file.edit.requested" | "file.edit.completed" => {
            let mut paths: Vec<String> = Vec::new();
            if let Some(s) = p["rel_path"].as_str() {
                paths.push(s.to_string());
            }
            for key in ["targets", "changes"] {
                for t in p[key].as_array().into_iter().flatten() {
                    if let Some(s) = t["rel_path"].as_str() {
                        paths.push(s.to_string());
                    }
                }
            }
            paths.dedup();
            for path in &paths {
                out.push(Doc { field: "path", path: Some(path.clone()), text: path.clone() });
            }
            if kind == "file.edit.completed" {
                let mut patch = String::new();
                for h in p["structured_patch"].as_array().into_iter().flatten() {
                    for l in h["lines"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        patch.push_str(l);
                        patch.push('\n');
                    }
                }
                for c in p["changes"].as_array().into_iter().flatten() {
                    for key in ["unified_diff", "content"] {
                        if let Some(s) = c[key].as_str() {
                            patch.push_str(s);
                            patch.push('\n');
                        }
                    }
                }
                if !patch.trim().is_empty() {
                    let text: String = patch.chars().take(MAX_DOC).collect();
                    out.push(Doc { field: "patch", path: paths.first().cloned(), text });
                }
            }
        }
        _ => {}
    }
    out
}

impl Store {
    /// Index events of the given worktrees that are not indexed yet. Returns the number of events
    /// processed. Safe to repeat and to interrupt: each batch commits atomically.
    pub fn index_pending(&mut self, worktrees: &[String]) -> Result<usize> {
        let mut total = 0;
        for wt in worktrees {
            loop {
                let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let last: i64 = tx.query_row("SELECT COALESCE((SELECT last_rowid FROM search_progress WHERE worktree_id=?1),0)", [wt], |r| r.get(0))?;
                // events are indexed in rowid order: only the range above the high-water mark is examined
                let rows: Vec<(i64, String, String, Option<String>, String)> = {
                    let mut st = tx.prepare(
                        "SELECT e.rowid, e.key, e.kind, e.occurred_at, e.payload FROM events e JOIN source_records r ON r.key = e.record_key
                         WHERE e.rowid > ?3 AND r.worktree_id = ?1 AND NOT EXISTS (SELECT 1 FROM search_indexed s WHERE s.event_key = e.key)
                         ORDER BY e.rowid LIMIT ?2",
                    )?;
                    let it = st.query_map(rusqlite::params![wt, BATCH, last], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
                    it.collect::<std::result::Result<_, _>>()?
                };
                if rows.is_empty() {
                    // everything is indexed (also true for a database created before the high-water mark
                    // existed): record the mark once so later calls stay a cheap range scan
                    if last == 0 {
                        tx.execute(
                            "INSERT INTO search_progress(worktree_id, last_rowid)
                             SELECT ?1, MAX(e.rowid) FROM events e JOIN source_records r ON r.key = e.record_key WHERE r.worktree_id = ?1 HAVING MAX(e.rowid) IS NOT NULL
                             ON CONFLICT(worktree_id) DO UPDATE SET last_rowid = MAX(last_rowid, excluded.last_rowid)",
                            [wt],
                        )?;
                    }
                    tx.commit()?;
                    break;
                }
                let top = rows.iter().map(|r| r.0).max().unwrap_or(last);
                for (_, key, kind, at, payload) in &rows {
                    let p: Value = serde_json::from_str(payload).unwrap_or(Value::Null);
                    let provider = p["provider"].as_str();
                    let session = p["native_session_id"].as_str();
                    for d in documents(kind, &p) {
                        tx.execute(
                            "INSERT INTO search_fts(text, event_key, worktree_id, field, provider, session, path, occurred_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                            rusqlite::params![d.text, key, wt, d.field, provider, session, d.path, at],
                        )?;
                    }
                    tx.execute("INSERT OR IGNORE INTO search_indexed(event_key, worktree_id) VALUES (?1,?2)", rusqlite::params![key, wt])?;
                }
                tx.execute("INSERT INTO search_progress(worktree_id, last_rowid) VALUES (?1,?2) ON CONFLICT(worktree_id) DO UPDATE SET last_rowid=excluded.last_rowid", rusqlite::params![wt, top])?;
                total += rows.len();
                tx.commit()?;
            }
        }
        Ok(total)
    }

    /// Drop and rebuild the index of the given worktrees from retained events only.
    pub fn rebuild_index(&mut self, worktrees: &[String]) -> Result<usize> {
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for wt in worktrees {
            tx.execute("DELETE FROM search_fts WHERE worktree_id=?1", [wt])?;
            tx.execute("DELETE FROM search_indexed WHERE worktree_id=?1", [wt])?;
            tx.execute("DELETE FROM search_progress WHERE worktree_id=?1", [wt])?;
        }
        tx.commit()?;
        self.index_pending(worktrees)
    }

    pub fn search_coverage(&self, worktrees: &[String]) -> Result<Coverage> {
        let (mut pending, mut indexed) = (0i64, 0i64);
        for wt in worktrees {
            // indexed rows come from an index-only count; pending is a range scan above the high-water mark
            indexed += self.conn.query_row("SELECT COUNT(*) FROM search_indexed WHERE worktree_id=?1", [wt], |r| r.get::<_, i64>(0))?;
            pending += self.conn.query_row(
                "SELECT COUNT(*) FROM events e JOIN source_records r ON r.key = e.record_key
                 WHERE e.rowid > COALESCE((SELECT last_rowid FROM search_progress WHERE worktree_id=?1),0)
                   AND r.worktree_id=?1 AND NOT EXISTS (SELECT 1 FROM search_indexed s WHERE s.event_key = e.key)",
                [wt],
                |r| r.get::<_, i64>(0),
            )?;
        }
        Ok(Coverage { retained_events: indexed + pending, indexed_events: indexed, pending_events: pending })
    }

    /// Search the given (already authorized) worktrees. Callers decide scope; nothing outside it is
    /// ever read. Index rows whose event no longer exists are not served.
    pub fn search(&self, worktrees: &[String], q: &Query) -> Result<Page> {
        let expr = fts_query(&q.text)?;
        if let Some(f) = &q.field {
            if !FIELDS.contains(&f.as_str()) {
                return Err(Error::Invalid(format!("unknown --kind {f:?}; one of {}", FIELDS.join(", "))));
            }
        }
        let limit = q.limit.clamp(1, 200);
        let coverage = self.search_coverage(worktrees)?;
        if worktrees.is_empty() {
            return Ok(Page { hits: vec![], offset: q.offset, limit, more: false, coverage, unknown_time_excluded: 0 });
        }
        // (condition, bound values): scope and metadata filters first, date filters kept apart so the
        // "no known time" count can reuse everything but the dates
        type Cond = (String, Vec<Sql>);
        let mut base: Vec<Cond> = vec![(
            format!("f.worktree_id IN ({})", vec!["?"; worktrees.len()].join(",")),
            worktrees.iter().map(|w| Sql::Text(w.clone())).collect(),
        )];
        if let Some(v) = &q.provider {
            base.push(("f.provider = ?".into(), vec![Sql::Text(v.clone())]));
        }
        if let Some(v) = &q.session {
            base.push(("f.session = ?".into(), vec![Sql::Text(v.clone())]));
        }
        if let Some(v) = &q.field {
            base.push(("f.field = ?".into(), vec![Sql::Text(v.clone())]));
        }
        if let Some(v) = &q.file {
            let v = v.trim_start_matches("./").trim_end_matches('/').to_string();
            base.push((
                "(f.path = ? OR substr(f.path, 1, ?) = ?)".into(),
                vec![Sql::Text(v.clone()), Sql::Integer(v.chars().count() as i64 + 1), Sql::Text(format!("{v}/"))],
            ));
        }
        let mut dates: Vec<Cond> = Vec::new();
        if let Some(v) = &q.from {
            dates.push(("f.occurred_at >= ?".into(), vec![Sql::Text(v.clone())]));
        }
        if let Some(v) = &q.to {
            // a bare date includes that whole day
            let v = if v.len() == 10 { format!("{v}T23:59:59.999Z") } else { v.clone() };
            dates.push(("f.occurred_at <= ?".into(), vec![Sql::Text(v)]));
        }
        let join = |cs: &[&Cond]| -> (String, Vec<Sql>) {
            (cs.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(" AND "), cs.iter().flat_map(|c| c.1.iter().cloned()).collect())
        };
        let all: Vec<&Cond> = base.iter().chain(dates.iter()).collect();
        let (filters, fargs) = join(&all);
        let sql = format!(
            "SELECT f.event_key, f.worktree_id, f.field, f.provider, f.session, f.path, f.occurred_at,
                    snippet(search_fts, 0, '«', '»', '…', 14), bm25(search_fts)
             FROM search_fts f JOIN events e ON e.key = f.event_key
             WHERE search_fts MATCH ? AND {filters}
             ORDER BY bm25(search_fts), f.rowid
             LIMIT ? OFFSET ?"
        );
        let mut a: Vec<Sql> = vec![Sql::Text(expr.clone())];
        a.extend(fargs);
        a.push(Sql::Integer(limit as i64 + 1));
        a.push(Sql::Integer(q.offset as i64));
        let mut st = self.conn.prepare(&sql)?;
        let mut hits: Vec<Hit> = st
            .query_map(params_from_iter(a), |r| {
                Ok(Hit {
                    event_key: r.get(0)?,
                    worktree_id: r.get(1)?,
                    field: r.get(2)?,
                    provider: r.get(3)?,
                    session: r.get(4)?,
                    path: r.get(5)?,
                    occurred_at: r.get(6)?,
                    snippet: r.get(7)?,
                    rank: r.get(8)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        let more = hits.len() > limit;
        hits.truncate(limit);
        let unknown_time_excluded: i64 = if dates.is_empty() {
            0
        } else {
            let b: Vec<&Cond> = base.iter().collect();
            let (f2, a2) = join(&b);
            let sql = format!("SELECT COUNT(*) FROM search_fts f JOIN events e ON e.key = f.event_key WHERE search_fts MATCH ? AND f.occurred_at IS NULL AND {f2}");
            let mut args: Vec<Sql> = vec![Sql::Text(expr)];
            args.extend(a2);
            self.conn.query_row(&sql, params_from_iter(args), |r| r.get(0))?
        };
        Ok(Page { hits, offset: q.offset, limit, more, coverage, unknown_time_excluded })
    }
}

#[cfg(test)]
mod tests {
    use super::fts_query;

    #[test]
    fn user_text_is_always_literal() {
        assert_eq!(fts_query("token refresh").unwrap(), "\"token\" \"refresh\"");
        assert_eq!(fts_query("\"exact phrase\" word").unwrap(), "\"exact phrase\" \"word\"");
        // operators and column filters are plain text
        assert_eq!(fts_query("a OR b NEAR c text:x *").unwrap(), "\"a\" \"OR\" \"b\" \"NEAR\" \"c\" \"text:x\"");
        assert_eq!(fts_query("say \"hi\"\"there\"").unwrap(), "\"say\" \"hi\" \"there\"");
        assert!(fts_query("   ").is_err());
        assert!(fts_query("- * ()").is_err(), "only punctuation cannot match a token");
        assert_eq!(fts_query("a\u{1b}[31mb").unwrap(), "\"a [31mb\"");
    }
}
