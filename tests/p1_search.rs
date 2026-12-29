//! Historical search (#10 section 6): FTS5 over retained evidence, literal queries, scope, lifecycle.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use wai::git;
use wai::ingest::{import_file, Provider};
use wai::search::{fts_query, Query};
use wai::storage::Store;

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success());
}

struct Repo {
    _d: tempfile::TempDir,
    files: tempfile::TempDir,
    top: PathBuf,
    wt: String,
}

fn repo(store: &mut Store) -> Repo {
    let d = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(d.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::write(top.join("a.txt"), "x\n").unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "b"]);
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    Repo { _d: d, files: tempfile::tempdir().unwrap(), top, wt }
}

fn l(v: serde_json::Value) -> String {
    serde_json::to_string(&v).unwrap()
}

/// A small Claude session: prompt, agent text, a Bash command, and a structured Edit with result.
fn session(r: &Repo, sid: &str, prompt: &str, at: &str) -> String {
    let cwd = r.top.to_string_lossy();
    let file = r.top.join("src/lib.rs");
    [
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-u1"),"timestamp":at,"message":{"role":"user","content":prompt}})),
        l(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-a1"),"timestamp":at,"message":{"role":"assistant","content":[{"type":"text","text":"I will refactor the tokenizer module now."}]}})),
        l(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-a2"),"timestamp":at,"message":{"role":"assistant","content":[{"type":"tool_use","id":format!("{sid}-t1"),"name":"Bash","input":{"command":"cargo test --lib parse_header"}}]}})),
        l(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-a3"),"timestamp":at,"message":{"role":"assistant","content":[{"type":"tool_use","id":format!("{sid}-t2"),"name":"Edit","input":{"file_path":file,"old_string":"fn old_name()","new_string":"fn renamed_helper()"}}]}})),
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-u2"),"timestamp":at,"toolUseResult":{"filePath":file,"type":"update","structuredPatch":[{"oldStart":3,"oldLines":1,"newLines":1,"lines":["-fn old_name()","+fn renamed_helper()"]}],"userModified":false},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("{sid}-t2"),"is_error":false,"content":"ok"}]}})),
    ]
    .join("\n")
        + "\n"
}

fn load(store: &mut Store, r: &Repo, sid: &str, prompt: &str, at: &str) {
    let f = r.files.path().join(format!("{sid}.jsonl"));
    fs::write(&f, session(r, sid, prompt, at)).unwrap();
    import_file(store, Provider::Claude, &f).unwrap();
}

fn q(text: &str) -> Query {
    Query { text: text.into(), limit: 50, ..Default::default() }
}

#[test]
fn finds_prompts_agent_text_commands_paths_and_patches_with_labels_and_source_links() {
    let mut s = Store::open_in_memory().unwrap();
    let r = repo(&mut s);
    load(&mut s, &r, "s1", "Please add retry logic to the uploader", "2026-12-01T10:00:00Z");
    let ids = vec![r.wt.clone()];
    assert_eq!(s.search_coverage(&ids).unwrap().pending_events, s.search_coverage(&ids).unwrap().retained_events, "nothing indexed yet");
    assert!(s.index_pending(&ids).unwrap() > 0);
    let cov = s.search_coverage(&ids).unwrap();
    assert_eq!((cov.pending_events, cov.indexed_events == cov.retained_events), (0, true));
    for (text, field) in [("retry uploader", "prompt"), ("tokenizer", "agent"), ("parse_header", "command"), ("src lib", "path"), ("renamed_helper", "patch")] {
        let p = s.search(&ids, &q(text)).unwrap();
        let h = p.hits.iter().find(|h| h.field == field).unwrap_or_else(|| panic!("{text}: {:?}", p.hits));
        assert_eq!(h.provider.as_deref(), Some("claude-code"));
        assert_eq!(h.session.as_deref(), Some("s1"));
        assert!(h.snippet.contains('«'), "match is marked in the excerpt");
        // every hit links back to a stored event
        assert!(s.event_rows(Some(&r.wt)).unwrap().len() as i64 == s.count("events").unwrap() && !h.event_key.is_empty());
    }
    // a repeated phrase works as a phrase, not as bag of words
    assert!(!s.search(&ids, &q("\"retry logic\"")).unwrap().hits.is_empty());
    assert!(s.search(&ids, &q("\"logic retry\"")).unwrap().hits.is_empty());
    // indexing again is idempotent
    assert_eq!(s.index_pending(&ids).unwrap(), 0);
    // empty result is a normal, non-error outcome
    assert!(s.search(&ids, &q("zzzunknownzzz")).unwrap().hits.is_empty());
}

#[test]
fn hostile_query_text_is_literal_never_fts_syntax_or_an_error() {
    let mut s = Store::open_in_memory().unwrap();
    let r = repo(&mut s);
    load(&mut s, &r, "s1", "NEAR the edge AND the OR gate; text:column -minus", "2026-12-01T10:00:00Z");
    let ids = vec![r.wt.clone()];
    s.index_pending(&ids).unwrap();
    let events_before = s.count("events").unwrap();
    for t in ["AND", "OR NEAR", "text:column", "\"unbalanced", "a\" OR \"b", "NEAR(a b)", "col:x*", "-minus", "'; DROP TABLE events; --", "\\ \u{1b}[31m"] {
        // only text with no letter or digit at all may be refused; everything else is a normal query
        match s.search(&ids, &q(t)) {
            Ok(_) => {}
            Err(e) => assert!(t.chars().all(|c| !c.is_alphanumeric()), "{t:?} errored: {e}"),
        }
    }
    assert_eq!(s.count("events").unwrap(), events_before, "SQL injection attempt changed nothing");
    assert!(!s.search(&ids, &q("AND OR")).unwrap().hits.is_empty(), "operator words are searchable text");
    assert!(fts_query("* - ()").is_err());
    assert!(s.search(&ids, &Query { text: "x".into(), field: Some("nope".into()), ..Default::default() }).is_err());
}

#[test]
fn scope_is_enforced_and_groups_keep_repository_identity() {
    let mut s = Store::open_in_memory().unwrap();
    let a = repo(&mut s);
    let b = repo(&mut s);
    load(&mut s, &a, "sa", "alpha-only widget", "2026-12-01T10:00:00Z");
    load(&mut s, &b, "sb", "beta-only widget", "2026-12-02T10:00:00Z");
    let all = vec![a.wt.clone(), b.wt.clone()];
    s.index_pending(&all).unwrap();
    let in_a = s.search(std::slice::from_ref(&a.wt), &q("widget")).unwrap();
    assert!(in_a.hits.iter().all(|h| h.worktree_id == a.wt) && !in_a.hits.is_empty());
    assert!(s.search(std::slice::from_ref(&a.wt), &q("beta")).unwrap().hits.is_empty(), "no content from outside the scope");
    let both = s.search(&all, &q("widget")).unwrap();
    assert!(both.hits.iter().any(|h| h.worktree_id == a.wt) && both.hits.iter().any(|h| h.worktree_id == b.wt));
    // identical path in both repos does not collide
    let p = s.search(&all, &Query { field: Some("path".into()), file: Some("src/lib.rs".into()), ..q("lib") }).unwrap();
    assert_eq!(p.hits.iter().map(|h| h.worktree_id.clone()).collect::<std::collections::BTreeSet<_>>().len(), 2);
    assert!(s.search(&[], &q("widget")).unwrap().hits.is_empty());
}

#[test]
fn filters_provider_session_file_kind_and_dates_with_unknown_times_reported() {
    let mut s = Store::open_in_memory().unwrap();
    let r = repo(&mut s);
    load(&mut s, &r, "s1", "gadget in december", "2026-12-01T10:00:00Z");
    load(&mut s, &r, "s2", "gadget in november", "2026-11-01T10:00:00Z");
    let ids = vec![r.wt.clone()];
    s.index_pending(&ids).unwrap();
    let sessions = |p: &wai::search::Page| p.hits.iter().filter_map(|h| h.session.clone()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(sessions(&s.search(&ids, &Query { session: Some("s2".into()), ..q("gadget") }).unwrap()), ["s2".to_string()].into());
    assert!(s.search(&ids, &Query { provider: Some("codex".into()), ..q("gadget") }).unwrap().hits.is_empty());
    assert!(!s.search(&ids, &Query { provider: Some("claude-code".into()), ..q("gadget") }).unwrap().hits.is_empty());
    let dec = s.search(&ids, &Query { from: Some("2026-12-01".into()), to: Some("2026-12-01".into()), ..q("gadget") }).unwrap();
    assert_eq!(sessions(&dec), ["s1".to_string()].into(), "a bare end date includes that whole day");
    let nov = s.search(&ids, &Query { to: Some("2026-11-30".into()), ..q("gadget") }).unwrap();
    assert_eq!(sessions(&nov), ["s2".to_string()].into());
    // file filter matches a file or a directory prefix, not a lookalike
    let f = |p: &str| s.search(&ids, &Query { file: Some(p.into()), field: Some("path".into()), ..q("src lib") }).unwrap().hits.len();
    assert!(f("src/lib.rs") > 0 && f("src") > 0 && f("./src/") > 0);
    assert_eq!(f("sr"), 0);
    assert_eq!(f("src/lib"), 0);
    let by_kind = s.search(&ids, &Query { field: Some("prompt".into()), ..q("gadget") }).unwrap();
    assert!(by_kind.hits.iter().all(|h| h.field == "prompt"));
}

#[test]
fn ranking_is_deterministic_and_pagination_is_stable() {
    let mut s = Store::open_in_memory().unwrap();
    let r = repo(&mut s);
    for i in 0..12 {
        load(&mut s, &r, &format!("s{i:02}"), &format!("common term number {i} common"), &format!("2026-12-{:02}T10:00:00Z", i + 1));
    }
    let ids = vec![r.wt.clone()];
    s.index_pending(&ids).unwrap();
    let full = s.search(&ids, &Query { limit: 200, ..q("common") }).unwrap();
    let again = s.search(&ids, &Query { limit: 200, ..q("common") }).unwrap();
    assert_eq!(full.hits.iter().map(|h| &h.event_key).collect::<Vec<_>>(), again.hits.iter().map(|h| &h.event_key).collect::<Vec<_>>());
    let mut paged = Vec::new();
    let mut off = 0;
    loop {
        let p = s.search(&ids, &Query { limit: 5, offset: off, ..q("common") }).unwrap();
        paged.extend(p.hits.iter().map(|h| h.event_key.clone()));
        if !p.more {
            break;
        }
        off += 5;
    }
    assert_eq!(paged, full.hits.iter().map(|h| h.event_key.clone()).collect::<Vec<_>>(), "pages concatenate to the full ordered result");
    assert!(full.hits.windows(2).all(|w| w[0].rank <= w[1].rank), "bm25: lower is better");
}

#[test]
fn clear_and_remove_purge_the_index_and_stale_rows_are_never_served() {
    let data = tempfile::tempdir().unwrap();
    let mut s = Store::open(data.path()).unwrap();
    let a = repo(&mut s);
    let b = repo(&mut s);
    load(&mut s, &a, "sa", "purgeable secret topic", "2026-12-01T10:00:00Z");
    load(&mut s, &b, "sb", "purgeable other topic", "2026-12-01T10:00:00Z");
    let ids = vec![a.wt.clone(), b.wt.clone()];
    s.index_pending(&ids).unwrap();
    let rows_a = s.count("search_fts").unwrap();
    assert!(rows_a > 0 && !s.search(std::slice::from_ref(&a.wt), &q("purgeable")).unwrap().hits.is_empty());
    s.clear_worktree(&a.wt).unwrap();
    assert!(s.search(std::slice::from_ref(&a.wt), &q("purgeable")).unwrap().hits.is_empty());
    assert_eq!(s.search_coverage(std::slice::from_ref(&a.wt)).unwrap().indexed_events, 0);
    assert!(s.count("search_fts").unwrap() < rows_a, "index rows deleted, not just hidden");
    assert!(!s.search(std::slice::from_ref(&b.wt), &q("purgeable")).unwrap().hits.is_empty(), "other scopes untouched");
    // an orphan index row whose event is gone must not be served even if it somehow survived
    let raw = rusqlite::Connection::open(data.path().join("wai.sqlite3")).unwrap();
    raw.execute("INSERT INTO search_fts(text, event_key, worktree_id, field) VALUES ('ghost purgeable', 'no-such-event', ?1, 'prompt')", [&b.wt]).unwrap();
    drop(raw);
    assert!(s.search(std::slice::from_ref(&b.wt), &q("ghost")).unwrap().hits.is_empty());
    s.remove_worktree(&b.wt).unwrap();
    assert_eq!(s.count("search_indexed").unwrap(), 0);
    let raw = rusqlite::Connection::open(data.path().join("wai.sqlite3")).unwrap();
    let left: i64 = raw.query_row("SELECT COUNT(*) FROM search_fts WHERE event_key <> 'no-such-event'", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[test]
fn redacted_secrets_are_not_searchable_and_rebuild_uses_only_retained_events() {
    let mut s = Store::open_in_memory().unwrap();
    let r = repo(&mut s);
    load(&mut s, &r, "s1", "deploy with AWS_KEY=AKIAIOSFODNN7EXAMPLE and password=hunter2hunter2 then ship", "2026-12-01T10:00:00Z");
    let ids = vec![r.wt.clone()];
    s.index_pending(&ids).unwrap();
    assert!(s.search(&ids, &q("AKIAIOSFODNN7EXAMPLE")).unwrap().hits.is_empty());
    assert!(s.search(&ids, &q("hunter2hunter2")).unwrap().hits.is_empty());
    assert!(!s.search(&ids, &q("deploy ship")).unwrap().hits.is_empty());
    let before = s.search(&ids, &Query { limit: 200, ..q("deploy") }).unwrap().hits.len();
    s.rebuild_index(&ids).unwrap();
    assert_eq!(s.search(&ids, &Query { limit: 200, ..q("deploy") }).unwrap().hits.len(), before);
}

#[test]
fn cli_output_is_terminal_safe_in_text_and_json() {
    let data = tempfile::tempdir().unwrap();
    let mut s = Store::open(data.path()).unwrap();
    let r = repo(&mut s);
    load(&mut s, &r, "s1", "needle \u{1b}]0;pwned\u{7} \u{1b}[31mred\u{1b}[0m\nsecond line", "2026-12-01T10:00:00Z");
    drop(s);
    for args in [&["search", "needle"][..], &["search", "needle", "--json"], &["search", "zzzzzz"]] {
        let o = Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data.path()).arg("-C").arg(&r.top).args(args).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(!o.stdout.iter().any(|b| *b == 0x1b || *b == 0x07), "raw terminal control in output of {args:?}");
    }
    let o = Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data.path()).arg("-C").arg(&r.top).args(["search", "zzzzzz"]).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("does not prove"), "empty result says what it means");
    let o = Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data.path()).arg("-C").arg(&r.top).args(["search", "needle", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["hits"][0]["worktree"].is_string() && v["coverage"]["pending_events"] == 0);
    // outside a registered checkout there is no implicit global search
    let other = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data.path()).arg("-C").arg(other.path()).args(["search", "needle"]).output().unwrap();
    assert!(!o.status.success());
}

#[test]
fn events_without_a_known_time_are_excluded_by_date_filters_and_counted() {
    use wai::capture::{capture, drain, Outcome};
    let data = tempfile::tempdir().unwrap();
    let mut s = Store::open(data.path()).unwrap();
    let r = repo(&mut s);
    s.set_live_capture(&r.wt, true).unwrap();
    let raw = fs::read_to_string("tests/fixtures/hooks/claude-edit.jsonl").unwrap().replace("__FX_CWD__", &r.top.to_string_lossy());
    for line in raw.lines() {
        assert_eq!(capture(data.path(), Provider::Claude, line.as_bytes()), Outcome::Stored);
    }
    drain(&mut s, 100).unwrap();
    let ids = vec![r.wt.clone()];
    s.index_pending(&ids).unwrap();
    let all = s.search(&ids, &q("Edit tool")).unwrap();
    assert!(all.hits.iter().any(|h| h.occurred_at.is_none()), "hook prompts carry no occurrence time");
    assert_eq!(all.unknown_time_excluded, 0, "nothing is excluded without a date filter");
    let dated = s.search(&ids, &Query { from: Some("2000-01-01".into()), ..q("Edit tool") }).unwrap();
    assert!(dated.hits.iter().all(|h| h.occurred_at.is_some()));
    assert!(dated.unknown_time_excluded >= 1, "excluded matches are reported, not silently dropped");
}

#[test]
fn pending_is_tracked_by_a_high_water_mark_and_survives_new_events_and_legacy_databases() {
    let data = tempfile::tempdir().unwrap();
    let mut s = Store::open(data.path()).unwrap();
    let r = repo(&mut s);
    let ids = vec![r.wt.clone()];
    load(&mut s, &r, "s1", "first prompt about alpha", "2026-12-01T10:00:00Z");
    assert!(s.search_coverage(&ids).unwrap().pending_events > 0);
    assert!(s.index_pending(&ids).unwrap() > 0);
    let c = s.search_coverage(&ids).unwrap();
    assert_eq!((c.pending_events, c.retained_events), (0, c.indexed_events));
    assert_eq!(s.index_pending(&ids).unwrap(), 0, "nothing to do the second time");
    // new events after the mark are seen as pending, then indexed, and are searchable
    load(&mut s, &r, "s2", "second prompt about bravo", "2026-12-02T10:00:00Z");
    let c = s.search_coverage(&ids).unwrap();
    assert!(c.pending_events > 0 && c.retained_events == c.indexed_events + c.pending_events);
    assert!(s.index_pending(&ids).unwrap() > 0);
    assert_eq!(s.search(&ids, &q("bravo")).unwrap().hits.len(), 1);
    assert_eq!(s.search(&ids, &q("alpha")).unwrap().hits.len(), 1);
    // a database from before the mark existed (index rows, no progress row): still exact, mark restored
    rusqlite::Connection::open(data.path().join("wai.sqlite3")).unwrap().execute("DELETE FROM search_progress", []).unwrap();
    assert_eq!(s.search_coverage(&ids).unwrap().pending_events, 0);
    assert_eq!(s.index_pending(&ids).unwrap(), 0);
    assert_eq!(s.count("search_progress").unwrap(), 1, "the mark is recorded once everything is indexed");
    // clearing removes the mark, so a re-imported history is indexed from the start (rowids restart)
    s.clear_worktree(&r.wt).unwrap();
    assert_eq!(s.count("search_progress").unwrap(), 0);
    s.set_collect_history(&r.wt, true).unwrap();
    load(&mut s, &r, "s3", "third prompt about charlie", "2026-12-03T10:00:00Z");
    assert!(s.index_pending(&ids).unwrap() > 0);
    assert_eq!(s.search(&ids, &q("charlie")).unwrap().hits.len(), 1);
}
