//! Reproducible non-functional measurements (issue #5: ingest throughput, hook latency, memory,
//! database size, query latency). Synthetic, deterministic data. The numbers describe THIS machine and
//! THIS build only; they are measurements, not guarantees. Run through `scripts/nfr.sh` (release build,
//! peak memory via /usr/bin/time).
//!
//!   nfr_bench ingest   <dir> <records>
//!   nfr_bench query    <dir>                 (after ingest in the same dir)
//!   nfr_bench hook     <dir> <count> <par>   (real `wai capture` processes)
//!   nfr_bench oversize <dir>
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;
use wai::git;
use wai::graph::{explore, Root};
use wai::ingest::{import_file, Provider};
use wai::provenance::inspect;
use wai::search::Query;
use wai::storage::Store;

fn git_in(dir: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(dir).args(args).status().unwrap().success());
}

fn repo(parent: &Path, files: usize) -> PathBuf {
    let top = parent.join("repo");
    if !top.exists() {
        fs::create_dir_all(top.join("src")).unwrap();
        git_in(&top, &["init", "-q", "-b", "main"]);
        git_in(&top, &["config", "user.email", "bench@example.invalid"]);
        git_in(&top, &["config", "user.name", "bench"]);
        for i in 0..files {
            fs::write(top.join(format!("src/f{i}.rs")), "fn a() {}\n\nfn old_name() {}\n").unwrap();
        }
        git_in(&top, &["add", "-A"]);
        // The baseline commit sits mid-way through the synthetic history (events are dated 2026-12-01..28):
        // evidence older than a file's last commit cannot explain an uncommitted change and is not loaded.
        let base = std::env::var("NFR_BASE_DATE").unwrap_or_else(|_| "2026-12-14T00:00:00Z".into());
        assert!(Command::new("git").current_dir(&top).env("GIT_COMMITTER_DATE", &base).env("GIT_AUTHOR_DATE", &base).args(["commit", "-qm", "base"]).status().unwrap().success());
    }
    fs::canonicalize(top).unwrap()
}

fn lcg(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    *seed >> 33
}

const WORDS: &[&str] = &[
    "refactor", "tokenizer", "retry", "uploader", "header", "parse", "module", "config", "session", "stream", "cache", "index", "render", "layout", "buffer", "socket",
    "timeout", "schema", "migrate", "handler",
];

fn sentence(seed: &mut u64, n: usize) -> String {
    (0..n).map(|_| WORDS[lcg(seed) as usize % WORDS.len()]).collect::<Vec<_>>().join(" ")
}

/// Realistic mix per turn: prompt, agent text, shell command + result, and every 5th turn a structured edit.
fn transcript(top: &Path, records: usize, tag: &str) -> String {
    let mut seed = 42u64;
    let cwd = top.to_string_lossy().into_owned();
    let mut out = String::new();
    let (mut n, mut session) = (0usize, 0usize);
    let push = |v: serde_json::Value, out: &mut String, n: &mut usize| {
        out.push_str(&v.to_string());
        out.push('\n');
        *n += 1;
    };
    while n < records {
        let sid = format!("{tag}-sess-{session:05}");
        session += 1;
        for turn in 0..25 {
            let u = format!("{sid}-{turn}");
            let at = format!("2026-12-{:02}T10:{:02}:{:02}Z", 1 + session % 28, turn % 60, n % 60);
            push(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{u}-p"),"timestamp":at,"message":{"role":"user","content":sentence(&mut seed, 25)}}), &mut out, &mut n);
            push(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{u}-a"),"timestamp":at,"message":{"role":"assistant","content":[{"type":"text","text":sentence(&mut seed, 60)}]}}), &mut out, &mut n);
            push(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{u}-c"),"timestamp":at,"message":{"role":"assistant","content":[{"type":"tool_use","id":format!("{u}-tc"),"name":"Bash","input":{"command":format!("cargo test --lib {}", sentence(&mut seed, 3).replace(' ', "_"))}}]}}), &mut out, &mut n);
            push(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{u}-r"),"timestamp":at,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("{u}-tc"),"is_error":false,"content":"test result: ok"}]}}), &mut out, &mut n);
            if turn % 5 == 0 {
                let f = top.join(format!("src/f{}.rs", lcg(&mut seed) % 50));
                push(serde_json::json!({"type":"assistant","cwd":cwd,"sessionId":sid,"uuid":format!("{u}-e"),"timestamp":at,"message":{"role":"assistant","content":[{"type":"tool_use","id":format!("{u}-te"),"name":"Edit","input":{"file_path":f,"old_string":"fn old_name() {}","new_string":"fn renamed_helper() {}"}}]}}), &mut out, &mut n);
                push(serde_json::json!({"type":"user","cwd":cwd,"sessionId":sid,"uuid":format!("{u}-er"),"timestamp":at,"toolUseResult":{"filePath":f,"type":"update","structuredPatch":[{"oldStart":3,"oldLines":1,"newLines":1,"lines":["-fn old_name() {}","+fn renamed_helper() {}"]}],"userModified":false},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":format!("{u}-te"),"is_error":false,"content":"ok"}]}}), &mut out, &mut n);
            }
        }
    }
    out
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn dir_size(p: &Path) -> u64 {
    fs::read_dir(p).map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0)
}

fn timed<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let t = Instant::now();
    let r = f();
    (r, t.elapsed().as_secs_f64())
}

fn row(name: &str, value: String) {
    println!("| {name} | {value} |");
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let phase = a.get(1).map_or("", String::as_str);
    let dir = PathBuf::from(a.get(2).expect("dir"));
    fs::create_dir_all(&dir).unwrap();
    let data = dir.join("data");
    match phase {
        "ingest" => {
            let records: usize = a[3].parse().unwrap();
            let top = repo(&dir, 50);
            let text = transcript(&top, records, "b");
            let file = dir.join("bench.jsonl");
            fs::write(&file, &text).unwrap();
            let mb = text.len() as f64 / 1e6;
            drop(text);
            let mut s = Store::open(&data).unwrap();
            s.register(&git::locate(&top).unwrap(), true).unwrap();
            let (r, secs) = timed(|| import_file(&mut s, Provider::Claude, &file).unwrap());
            row("input", format!("{records} records, {mb:.1} MB"));
            row("import", format!("{secs:.2} s = {:.0} records/s, {:.1} MB/s", r.records_seen as f64 / secs, mb / secs));
            row("events stored", format!("{} (from {} new records)", r.events_new, r.records_new));
            let db = dir_size(&data);
            row("database on disk", format!("{:.1} MB, {:.0} bytes per input record", db as f64 / 1e6, db as f64 / records as f64));
            let (_, again) = timed(|| import_file(&mut s, Provider::Claude, &file).unwrap());
            row("re-import of the same file (resume, nothing new)", format!("{again:.3} s"));
        }
        "query" => {
            let top = fs::canonicalize(dir.join("repo")).unwrap();
            let mut s = Store::open(&data).unwrap();
            let wt = s.register(&git::locate(&top).unwrap(), false).unwrap().worktree_id;
            let ids = vec![wt.clone()];
            let before = dir_size(&data);
            let (n, idx) = timed(|| s.index_pending(&ids).unwrap());
            row("first index build", format!("{idx:.2} s for {n} events; index added {:.1} MB", (dir_size(&data) - before) as f64 / 1e6));
            let (_, noop) = timed(|| s.index_pending(&ids).unwrap());
            row("index no-op check", format!("{:.1} ms", noop * 1000.0));
            let base = |t: &str| Query { text: t.into(), limit: 20, ..Default::default() };
            let queries: Vec<(&str, Query)> = vec![
                ("one common term", base("refactor")),
                ("two terms", base("tokenizer retry")),
                ("phrase", base("\"cache index\"")),
                ("kind filter (prompt)", Query { field: Some("prompt".into()), ..base("socket") }),
                ("file filter", Query { file: Some("src/f7.rs".into()), ..base("renamed_helper") }),
                ("date range", Query { from: Some("2026-12-05".into()), to: Some("2026-12-10".into()), ..base("timeout") }),
                ("no match", base("zzzzqqqq")),
            ];
            for (name, q) in queries {
                let mut ms: Vec<f64> = (0..30).map(|_| timed(|| s.search(&ids, &q).unwrap()).1 * 1000.0).collect();
                let hits = s.search(&ids, &q).unwrap().hits.len();
                row(&format!("search: {name}"), format!("p50 {:.1} ms, p95 {:.1} ms ({hits} hits)", pct(&mut ms, 0.5), pct(&mut ms, 0.95)));
            }
            for i in 0..50 {
                fs::write(top.join(format!("src/f{i}.rs")), "fn a() {}\n\nfn renamed_helper() {}\n").unwrap();
            }
            if std::env::var_os("NFR_CHANGES_ONLY").is_some() {
                // only `wai changes` (what the UI does on start), so the process peak is its own
                let (c, t) = timed(|| inspect(&s, &wt, &top).unwrap());
                row("changes only: 50 changed files", format!("{t:.2} s ({} files)", c.files.len()));
                return;
            }
            let full = std::env::var_os("NFR_FULL").is_some(); // reference: load every event, every field
            let (events, ev) = timed(|| if full { s.events_detailed(&wt).unwrap() } else { s.events_compact(&wt, None, None).unwrap() });
            row(if full { "load all events, full payloads (reference)" } else { "load events for inspection (compact)" }, format!("{ev:.2} s ({} events)", events.len()));
            let (c, t) = timed(|| inspect(&s, &wt, &top).unwrap());
            row("changes: 50 changed files (events after their baseline commit)", format!("{t:.2} s ({} files)", c.files.len()));
            let (g, t) = timed(|| explore(&events, &c, &top, Root::Hunk { path: "src/f1.rs".into(), index: 0 }, 2).unwrap());
            row("graph depth 2 from one hunk", format!("{t:.3} s: {} nodes, {} edges, truncated {}", g.nodes.len(), g.edges.len(), g.truncated.len()));
            let (g, t) = timed(|| explore(&events, &c, &top, Root::File { path: "src/f1.rs".into() }, 4).unwrap());
            row("graph depth 4 from one file", format!("{t:.3} s: {} nodes, {} edges, truncated {}", g.nodes.len(), g.edges.len(), g.truncated.len()));
            let (turns, t) = timed(|| s.events_for_sessions(&wt, Some(200)).unwrap());
            row("session overview load", format!("{t:.2} s ({} events)", turns.len()));
        }
        "hook" => {
            let count: usize = a[3].parse().unwrap();
            let par: usize = a[4].parse().unwrap();
            let top = repo(&dir, 3);
            let mut s = Store::open(&data).unwrap();
            let wt = s.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
            s.set_live_capture(&wt, true).unwrap();
            drop(s);
            let exe = PathBuf::from(std::env::var("WAI_BIN").expect("WAI_BIN"));
            let fixture = fs::read_to_string("tests/fixtures/hooks/claude-edit.jsonl").unwrap().replace("__FX_CWD__", &top.to_string_lossy());
            let lines: Vec<String> = fixture.lines().map(str::to_owned).collect();
            let per = count / par;
            let started = Instant::now();
            let handles: Vec<_> = (0..par)
                .map(|w| {
                    let (exe, data, lines) = (exe.clone(), data.clone(), lines.clone());
                    std::thread::spawn(move || {
                        let (mut ms, mut bad) = (Vec::new(), 0usize);
                        for i in 0..per {
                            let mut v: serde_json::Value = serde_json::from_str(&lines[i % lines.len()]).unwrap();
                            v["session_id"] = serde_json::json!(format!("bench-{w}-{i}"));
                            let t = Instant::now();
                            let mut c = Command::new(&exe).env("WAI_DATA_ROOT", &data).args(["capture", "--provider", "claude"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
                            c.stdin.take().unwrap().write_all(v.to_string().as_bytes()).unwrap();
                            let o = c.wait_with_output().unwrap();
                            ms.push(t.elapsed().as_secs_f64() * 1000.0);
                            if !o.status.success() || !o.stdout.starts_with(b"{") {
                                bad += 1;
                            }
                        }
                        (ms, bad)
                    })
                })
                .collect();
            let (mut all, mut bad) = (Vec::new(), 0);
            for h in handles {
                let (m, b) = h.join().unwrap();
                all.extend(m);
                bad += b;
            }
            let wall = started.elapsed().as_secs_f64();
            let n = all.len();
            let (p50, p95, max) = (pct(&mut all.clone(), 0.5), pct(&mut all.clone(), 0.95), pct(&mut all, 1.0));
            row(&format!("`wai capture`, {par} concurrent producer(s)"), format!("{n} calls in {wall:.1} s; p50 {p50:.1} ms, p95 {p95:.1} ms, max {max:.1} ms; non-neutral or failed {bad}"));
            let mut s = Store::open(&data).unwrap();
            row("pending after capture", format!("{} inbox rows; database {:.1} MB", s.inbox_len().unwrap(), dir_size(&data) as f64 / 1e6));
            let (d, t) = timed(|| wai::capture::drain(&mut s, usize::MAX / 2).unwrap());
            row("drain into evidence", format!("{d} records in {t:.2} s ({:.0}/s); inbox now {}", d as f64 / t.max(1e-9), s.inbox_len().unwrap()));
        }
        "oversize" => {
            let top = repo(&dir, 3);
            let cwd = top.to_string_lossy().into_owned();
            let mut text = transcript(&top, 2000, "x");
            let big = serde_json::json!({"type":"user","cwd":cwd,"sessionId":"big","uuid":"big-1","timestamp":"2026-12-01T10:00:00Z","message":{"role":"user","content":"x".repeat(7 * 1024 * 1024)}});
            text.push_str(&big.to_string());
            text.push('\n');
            text.push_str(&transcript(&top, 2000, "y"));
            let file = dir.join("big.jsonl");
            fs::write(&file, &text).unwrap();
            let mut s = Store::open(&data).unwrap();
            let wt = s.register(&git::locate(&top).unwrap(), true).unwrap().worktree_id;
            let (r, secs) = timed(|| import_file(&mut s, Provider::Claude, &file).unwrap());
            let longest = s.events_detailed(&wt).unwrap().iter().filter(|e| e.kind == "message.user").map(|e| e.payload["text"].as_str().unwrap_or("").len()).max().unwrap_or(0);
            row("4000 small records plus one 7 MiB record", format!("{secs:.2} s, {} records read, diagnostics {:?}", r.records_seen, r.diagnostics.iter().map(|d| d.kind).collect::<Vec<_>>()));
            row("longest stored prompt", format!("{longest} bytes (the 7 MiB record is bounded, not stored whole)"));
        }
        _ => eprintln!("usage: nfr_bench ingest|query|hook|oversize <dir> ..."),
    }
}
