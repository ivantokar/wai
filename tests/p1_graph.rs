//! Evidence graph (#8, first slice): typed edges with their own status, bounded deterministic traversal.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use wai::git;
use wai::graph::{explore, render, Graph, Root, MAX_DEGREE, MAX_DEPTH, MAX_EDGES, MAX_NODES};
use wai::ingest::{import_file, Provider};
use wai::provenance::{inspect, Comparison};
use wai::storage::Store;

fn g(top: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(top).args(args).status().unwrap().success());
}

struct Env {
    _d: tempfile::TempDir,
    files: tempfile::TempDir,
    top: PathBuf,
    store: Store,
    wt: String,
}

fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(d.path()).unwrap();
    g(&top, &["init", "-q", "-b", "main"]);
    g(&top, &["config", "user.email", "t@example.invalid"]);
    g(&top, &["config", "user.name", "T"]);
    fs::create_dir_all(top.join("src")).unwrap();
    fs::write(top.join("src/lib.rs"), "fn a()\n\nfn old_name()\n").unwrap();
    g(&top, &["add", "-A"]);
    g(&top, &["commit", "-qm", "b"]);
    let mut store = Store::open_in_memory().unwrap();
    let wt = store.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
    Env { _d: d, files: tempfile::tempdir().unwrap(), top, store, wt }
}

fn l(v: serde_json::Value) -> String {
    serde_json::to_string(&v).unwrap()
}

/// One Claude session: prompt, an Edit that renames the function (with a structured result), then a
/// successful test command (which must never be linked to the edit).
fn load(e: &mut Env, sid: &str, prompt: &str) {
    let cwd = e.top.to_string_lossy().into_owned();
    let file = e.top.join("src/lib.rs");
    let t = [
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-u1"),"timestamp":"2026-12-01T10:00:00Z","message":{"role":"user","content":prompt}})),
        l(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-a1"),"timestamp":"2026-12-01T10:00:01Z","message":{"role":"assistant","content":[{"type":"tool_use","id":format!("{sid}-t1"),"name":"Edit","input":{"file_path":file,"old_string":"fn old_name()","new_string":"fn renamed_helper()"}}]}})),
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-u2"),"timestamp":"2026-12-01T10:00:02Z","toolUseResult":{"filePath":file,"type":"update","structuredPatch":[{"oldStart":3,"oldLines":1,"newLines":1,"lines":["-fn old_name()","+fn renamed_helper()"]}],"userModified":false},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("{sid}-t1"),"is_error":false,"content":"ok"}]}})),
        l(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-a2"),"timestamp":"2026-12-01T10:00:03Z","message":{"role":"assistant","content":[{"type":"tool_use","id":format!("{sid}-t2"),"name":"Bash","input":{"command":"cargo test --lib unique_marker_cmd"}}]}})),
        l(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{sid}-u3"),"timestamp":"2026-12-01T10:00:04Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("{sid}-t2"),"is_error":false,"content":"test result: ok"}]}})),
    ]
    .join("\n")
        + "\n";
    let f = e.files.path().join(format!("{sid}.jsonl"));
    fs::write(&f, t).unwrap();
    import_file(&mut e.store, Provider::Claude, &f).unwrap();
}

fn apply_change(e: &Env) {
    fs::write(e.top.join("src/lib.rs"), "fn a()\n\nfn renamed_helper()\n").unwrap();
}

fn cmp(e: &Env) -> Comparison {
    inspect(&e.store, &e.wt, &e.top).unwrap()
}

fn graph(e: &Env, root: Root, depth: usize) -> Graph {
    let c = cmp(e);
    explore(&e.store.events_detailed(&e.wt).unwrap(), &c, &e.top, root, depth).unwrap()
}

fn hunk1() -> Root {
    Root::Hunk { path: "src/lib.rs".into(), index: 0 }
}

#[test]
fn hunk_leads_to_effect_prompt_and_source_with_honest_statuses() {
    let mut e = env();
    load(&mut e, "s1", "rename the helper function");
    apply_change(&e);
    let gr = graph(&e, hunk1(), 3);
    let kinds = |k: &str| gr.edges.iter().filter(|x| x.kind == k).collect::<Vec<_>>();
    let ca = kinds("current_attribution");
    assert_eq!(ca.len(), 1);
    assert_eq!((ca[0].status, ca[0].rule.as_str()), ("inferred", "CP-03"));
    assert!(ca[0].limitation.unwrap().contains("no independent before/after"));
    assert!(ca[0].from.starts_with("hunk:") && ca[0].to.starts_with("event:") && !ca[0].evidence.is_empty());
    assert_eq!(kinds("content_match")[0].status, "observed");
    // historical effect -> its request -> prompt as (inferred) task context
    assert!(!kinds("completes").is_empty() && kinds("completes").iter().all(|x| x.status == "observed"));
    let tc = kinds("task_context");
    assert!(!tc.is_empty() && tc.iter().all(|x| x.status == "inferred" && x.limitation.unwrap().contains("not proof")));
    assert!(gr.nodes.iter().any(|n| n.kind == "prompt" && n.label.contains("rename the helper")));
    assert!(gr.gaps.iter().any(|x| x.contains("Attribution stays inferred")));
    // every edge states method and keeps its own status: nothing derived is promoted to observed
    assert!(gr.edges.iter().all(|x| x.method == "graph.v1"));
    assert!(gr.edges.iter().filter(|x| matches!(x.kind, "task_context" | "current_attribution" | "file_candidate")).all(|x| x.status == "inferred"));
}

#[test]
fn no_verification_or_causal_edge_and_adjacent_commands_are_not_linked() {
    let mut e = env();
    load(&mut e, "s1", "rename it");
    apply_change(&e);
    for depth in 1..=MAX_DEPTH {
        let gr = graph(&e, hunk1(), depth);
        assert!(gr.edges.iter().all(|x| !matches!(x.kind, "verifies" | "causes" | "supersedes")));
        assert!(
            gr.nodes.iter().all(|n| !n.label.contains("unique_marker_cmd")),
            "a successful test command next to the edit must not appear as related (depth {depth})"
        );
        assert!(gr.gaps.iter().any(|x| x.contains("successful command is not treated as verifying")));
    }
}

#[test]
fn unknown_change_has_no_invented_relations() {
    let e = env();
    apply_change(&e);
    let gr = graph(&e, hunk1(), 4);
    assert!(gr.nodes.iter().all(|n| n.kind == "hunk" || n.kind == "file"));
    assert!(gr.edges.iter().all(|x| x.kind == "belongs_to"));
    assert!(gr.gaps.iter().any(|x| x.starts_with("Unknown: no supported evidence")));
}

#[test]
fn two_compatible_sessions_are_competing_candidates_not_ranked() {
    let mut e = env();
    load(&mut e, "sa", "first agent");
    load(&mut e, "sb", "second agent");
    apply_change(&e);
    let gr = graph(&e, hunk1(), 1);
    let ca: Vec<_> = gr.edges.iter().filter(|x| x.kind == "current_attribution").collect();
    assert_eq!(ca.len(), 2);
    assert!(ca.iter().all(|x| x.competing && x.status == "inferred"));
    assert!(gr.gaps.iter().any(|x| x.contains("None is preferred")));
    let text = render(&gr);
    assert!(text.matches("(competing candidate)").count() >= 2, "{text}");
}

#[test]
fn traversal_is_bounded_deterministic_and_explicit_about_truncation() {
    let mut e = env();
    for i in 0..60 {
        load(&mut e, &format!("s{i:02}"), &format!("prompt {i}"));
    }
    apply_change(&e);
    let a = graph(&e, Root::File { path: "src/lib.rs".into() }, 99);
    let b = graph(&e, Root::File { path: "src/lib.rs".into() }, 99);
    assert_eq!(a.depth, MAX_DEPTH, "depth is clamped");
    assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap(), "identical evidence gives an identical graph");
    assert!(a.nodes.len() <= MAX_NODES && a.edges.len() <= MAX_EDGES);
    // 60 compatible sessions overflow both the per-node degree and the node budget, and both are reported
    assert!(a.truncated.iter().any(|t| t.starts_with("degree_limit")) && a.truncated.iter().any(|t| t.starts_with("node_limit")), "{:?}", a.truncated);
    // every endpoint of every returned edge is a returned node (self-consistent when cut off)
    for x in &a.edges {
        assert!(a.nodes.iter().any(|n| n.id == x.from) && a.nodes.iter().any(|n| n.id == x.to), "dangling edge {x:?}");
    }
    // high-degree fan-out from the file is cut at the per-node limit
    let fan = a.edges.iter().filter(|x| x.from == "file:src/lib.rs" || x.to == "file:src/lib.rs").count();
    assert!(fan <= MAX_DEGREE + 5, "{fan}");
    // rendering terminates despite cycles and cross references
    assert!(render(&a).contains("(cross reference)"));
}

#[test]
fn invalid_roots_and_foreign_events_are_refused_without_leaking() {
    let mut e = env();
    load(&mut e, "s1", "x");
    apply_change(&e);
    let ev = e.store.events_detailed(&e.wt).unwrap();
    let c = cmp(&e);
    let key = ev.iter().find(|x| x.kind == "file.edit.completed").unwrap().key.clone();
    let run = |r: Root| explore(&ev, &c, &e.top, r, 2).map(|_| ()).map_err(|x| x.to_string());
    assert!(run(Root::Hunk { path: "nope.rs".into(), index: 0 }).unwrap_err().contains("no change"));
    assert!(run(Root::Hunk { path: "src/lib.rs".into(), index: 5 }).unwrap_err().contains("does not exist"));
    assert!(run(Root::Event { key: "abc".into() }).unwrap_err().contains("at least 8"));
    assert!(run(Root::Event { key: "ffffffffffff".into() }).unwrap_err().contains("no such event"));
    assert!(run(Root::Event { key: key[..12].to_string() }).is_ok());
    // an event of another checkout is simply not found here
    let other = {
        let mut o = env();
        load(&mut o, "so", "other repo");
        o.store.events_detailed(&o.wt).unwrap().iter().find(|x| x.kind == "message.user").unwrap().key.clone()
    };
    assert!(run(Root::Event { key: other[..12].to_string() }).unwrap_err().contains("no such event"));
    // after clearing, previously valid keys and evidence are gone
    e.store.clear_worktree(&e.wt).unwrap();
    let ev2 = e.store.events_detailed(&e.wt).unwrap();
    assert!(explore(&ev2, &cmp(&e), &e.top, Root::Event { key: key[..12].to_string() }, 2).is_err());
    let gr = explore(&ev2, &cmp(&e), &e.top, hunk1(), 3).unwrap();
    assert!(gr.edges.iter().all(|x| x.kind == "belongs_to"), "purged evidence is not resurrected");
}

#[test]
fn recorded_text_is_rendered_without_terminal_controls() {
    let mut e = env();
    load(&mut e, "s1", "evil \u{1b}]0;pwned\u{7} \u{1b}[31mred\u{1b}[0m");
    apply_change(&e);
    let text = render(&graph(&e, hunk1(), 3));
    assert!(text.contains("evil"));
    assert!(text.chars().all(|c| !c.is_control() || c == '\n'), "control character in graph output");
}

#[test]
fn cli_graph_text_json_and_argument_errors() {
    let data = tempfile::tempdir().unwrap();
    let mut s = Store::open(data.path()).unwrap();
    let mut e = env();
    // register the same checkout in the on-disk store the CLI uses
    let wt = s.register(&git::locate(&e.top).unwrap(), true).unwrap().worktree_id;
    e.store = s;
    e.wt = wt;
    load(&mut e, "s1", "rename the helper");
    apply_change(&e);
    drop(e.store);
    let run = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data.path()).arg("-C").arg(&e.top).arg("graph").args(args).output().unwrap();
    let o = run(&["--file", "src/lib.rs", "--hunk", "1"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(t.contains("current_attribution [Inferred; CP-03]") && t.contains("gap:"), "{t}");
    let o = run(&["--file", "src/lib.rs", "--hunk", "1", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["edges"].as_array().unwrap().iter().all(|x| x["method"] == "graph.v1") && v["root"].as_str().unwrap().starts_with("hunk:"));
    assert!(!run(&["--file", "src/lib.rs", "--hunk", "0"]).status.success());
    assert!(!run(&["--hunk", "1"]).status.success(), "--hunk needs --file");
    assert!(!run(&[]).status.success(), "a root is required");
    assert!(!run(&["--file", "x", "--event", "abcdefghij"]).status.success());
    // an event key printed by `wai search` is accepted
    let s = Command::new(env!("CARGO_BIN_EXE_wai")).env("WAI_DATA_ROOT", data.path()).arg("-C").arg(&e.top).args(["search", "--kind", "prompt", "rename", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&s.stdout).unwrap();
    let key = v["hits"][0]["event_key"].as_str().unwrap().to_string();
    assert!(run(&["--event", &key[..12]]).status.success());
}
