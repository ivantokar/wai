//! Bounded evidence graph (issue #8, first slice). A read-time projection over retained events and the
//! current comparison; nothing is stored, nothing is guessed.
//!
//! * Every edge carries its claim kind, status (observed / inferred), rule, reasons and evidence keys.
//!   Traversing edges never upgrades a status: an inferred premise stays inferred.
//! * Only relations the data supports are created. There is no `verifies` edge, no causal edge, and
//!   no edge from timeline adjacency, group membership, reads or test success. The one adjacency-based
//!   relation, `task_context`, is labelled inferred with its limitation spelled out.
//! * Traversal is breadth-first, deterministic, cycle-safe, and bounded in depth, nodes, edges and
//!   per-node degree. Hitting any bound is reported as truncation, never as completeness.
use crate::provenance::{Claim, Comparison};
use crate::storage::EventRow;
use crate::{Error, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

pub const METHOD: &str = "graph.v1";
pub const MAX_DEPTH: usize = 4;
pub const MAX_NODES: usize = 100;
pub const MAX_EDGES: usize = 200;
pub const MAX_DEGREE: usize = 25;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    /// hunk | file | event | prompt | session
    pub kind: &'static str,
    pub label: String,
    /// current (working tree / Git comparison) | historical (recorded) | context
    pub state: &'static str,
    pub worktree: String,
    /// hops from the root along the shortest explored route
    pub distance: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Edge {
    /// stored direction, never changed by traversal
    pub from: String,
    pub to: String,
    pub kind: &'static str,
    pub status: &'static str,
    pub rule: String,
    pub method: &'static str,
    pub reasons: Vec<String>,
    pub evidence: Vec<String>,
    pub limitation: Option<&'static str>,
    /// several recorded actions are compatible with the same change: none is ranked above another
    pub competing: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Graph {
    pub root: String,
    pub comparison_id: String,
    pub depth: usize,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// why the result is incomplete, if it is
    pub truncated: Vec<String>,
    /// what is deliberately not claimed or not available
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    Hunk { path: String, index: usize },
    File { path: String },
    /// full key or a unique prefix of at least 8 characters
    Event { key: String },
}

struct Ctx<'a> {
    events: &'a [EventRow],
    by_key: BTreeMap<&'a str, usize>,
    by_native: BTreeMap<String, Vec<usize>>,
    cmp: &'a Comparison,
    worktree: String,
    /// node the exploration started from (a file lists its hunks only when it is the root)
    root_id: String,
}

fn native_id(e: &EventRow) -> String {
    for k in ["tool_use_id", "call_id", "native_item_id"] {
        if let Some(s) = e.payload[k].as_str() {
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    String::new()
}

fn session_of(e: &EventRow) -> String {
    e.payload["native_session_id"].as_str().map_or_else(|| e.stream_id.clone(), str::to_owned)
}

fn first_line(s: &str, max: usize) -> String {
    s.lines().next().unwrap_or("").chars().take(max).collect()
}

fn event_label(e: &EventRow) -> String {
    let p = &e.payload;
    match e.kind.as_str() {
        "message.user" => format!("prompt: {}", first_line(p["text"].as_str().unwrap_or(""), 80)),
        "message.agent" => format!("agent statement: {}", first_line(p["text"].as_str().unwrap_or(""), 80)),
        "command.requested" | "command.completed" => format!("{}: {}", e.kind, first_line(p["command"].as_str().unwrap_or(""), 80)),
        k if k.starts_with("file.edit") => {
            let path = p["rel_path"].as_str().or_else(|| p["targets"][0]["rel_path"].as_str()).or_else(|| p["changes"][0]["rel_path"].as_str()).unwrap_or("?");
            format!("{k}: {path}")
        }
        "tool.requested" => format!("tool.requested: {}", p["tool_name"].as_str().unwrap_or("?")),
        "tool.completed" => format!("tool.completed: {}", p["outcome"].as_str().unwrap_or("?")),
        k => k.to_string(),
    }
}

fn event_node(c: &Ctx, e: &EventRow) -> Node {
    let (kind, state) = match e.kind.as_str() {
        "message.user" => ("prompt", "context"),
        _ => ("event", "historical"),
    };
    Node { id: format!("event:{}", e.key), kind, label: crate::render::inline(&event_label(e)), state, worktree: c.worktree.clone(), distance: 0 }
}

fn session_node(c: &Ctx, e: &EventRow) -> Node {
    let sid = session_of(e);
    let provider = e.payload["provider"].as_str().unwrap_or("unknown");
    Node { id: format!("session:{sid}"), kind: "session", label: crate::render::inline(&format!("session {} ({provider})", &sid[..sid.len().min(8)])), state: "context", worktree: c.worktree.clone(), distance: 0 }
}

fn file_node(c: &Ctx, path: &str) -> Node {
    Node { id: format!("file:{path}"), kind: "file", label: crate::render::inline(path), state: "current", worktree: c.worktree.clone(), distance: 0 }
}

fn hunk_node(c: &Ctx, path: &str, i: usize) -> Node {
    let b = c.cmp.files.iter().find(|f| f.path == path).and_then(|f| f.hunks.get(i)).map(|h| h.block.clone());
    let label = match b {
        Some(b) => format!("{path} hunk {} @{} (-{} +{})", i + 1, b.old_pos, b.removed.len(), b.added.len()),
        None => format!("{path} hunk {}", i + 1),
    };
    Node { id: format!("hunk:{path}#{i}"), kind: "hunk", label: crate::render::inline(&label), state: "current", worktree: c.worktree.clone(), distance: 0 }
}

#[allow(clippy::too_many_arguments)] // a flat constructor for one record; a builder would only add noise
fn edge(from: &str, to: &str, kind: &'static str, status: &'static str, rule: &str, reasons: Vec<String>, evidence: Vec<String>, limitation: Option<&'static str>) -> Edge {
    Edge { from: from.to_string(), to: to.to_string(), kind, status, rule: rule.to_string(), method: METHOD, reasons, evidence, limitation, competing: false }
}

fn claim_edges(from: &str, claims: &[Claim]) -> Vec<(Edge, String)> {
    let mut out = Vec::new();
    for c in claims {
        let actions: BTreeSet<&str> = c.evidence.iter().map(|r| r.native_id.as_str()).collect();
        for r in &c.evidence {
            let to = format!("event:{}", r.event_key);
            let mut e = edge(
                from,
                &to,
                c.claim,
                c.status,
                c.rule,
                c.reasons.iter().map(|s| s.to_string()).collect(),
                vec![r.event_key.clone()],
                match c.claim {
                    "current_attribution" => Some("provider-reported effect; no independent before/after state or lineage is recorded"),
                    "file_candidate" => Some("file-level association only; says nothing about which lines"),
                    _ => None,
                },
            );
            e.competing = actions.len() > 1 && from.starts_with("hunk:");
            out.push((e, to));
        }
    }
    out
}

impl Ctx<'_> {
    fn ev(&self, id: &str) -> Option<&EventRow> {
        self.by_key.get(id.strip_prefix("event:")?).map(|i| &self.events[*i])
    }

    fn nearest_prompt(&self, e: &EventRow) -> Option<&EventRow> {
        self.events.iter().filter(|p| p.kind == "message.user" && p.stream_id == e.stream_id && p.ordinal <= e.ordinal).max_by_key(|p| p.ordinal)
    }

    /// All direct relations of a node, each as (edge as stored, neighbour node, traversed in inverse direction).
    fn neighbors(&self, id: &str) -> Vec<(Edge, Node, bool)> {
        let mut out: Vec<(Edge, Node, bool)> = Vec::new();
        if let Some(rest) = id.strip_prefix("hunk:") {
            let (path, idx) = rest.rsplit_once('#').unwrap_or((rest, "0"));
            let idx: usize = idx.parse().unwrap_or(0);
            let Some(f) = self.cmp.files.iter().find(|f| f.path == path) else { return out };
            out.push((edge(id, &format!("file:{path}"), "belongs_to", "observed", "git-comparison", vec!["hunk_of_file".into()], vec![], None), file_node(self, path), false));
            if let Some(h) = f.hunks.get(idx) {
                for (e, to) in claim_edges(id, &h.claims) {
                    if let Some(ev) = self.ev(&to) {
                        out.push((e, event_node(self, ev), false));
                    }
                }
            }
        } else if let Some(path) = id.strip_prefix("file:") {
            if let Some(f) = self.cmp.files.iter().find(|f| f.path == path) {
                for i in (0..f.hunks.len()).filter(|_| id == self.root_id) {
                    out.push((edge(&format!("hunk:{path}#{i}"), id, "belongs_to", "observed", "git-comparison", vec!["hunk_of_file".into()], vec![], None), hunk_node(self, path, i), true));
                }
                for (e, to) in claim_edges(id, &f.file_claims) {
                    if let Some(ev) = self.ev(&to) {
                        out.push((e, event_node(self, ev), false));
                    }
                }
            }
            // recorded edit requests that named this file as their target
            for e in self.events.iter().filter(|e| e.kind == "file.edit.requested") {
                let named = e.payload["targets"].as_array().into_iter().flatten().any(|t| t["rel_path"].as_str() == Some(path));
                if named {
                    out.push((edge(&format!("event:{}", e.key), id, "targets", "observed", "recorded-target", vec!["intended_target".into()], vec![e.key.clone()], Some("intended target, not proof of a successful change")), event_node(self, e), true));
                }
            }
        } else if let Some(sid) = id.strip_prefix("session:") {
            // a session is a hub: its members are listed only when it is the root of the exploration
            for e in self.events.iter().filter(|e| id == self.root_id && e.kind == "message.user" && session_of(e) == sid) {
                out.push((edge(&format!("event:{}", e.key), id, "belongs_to", "observed", "native-session", vec!["native_membership".into()], vec![e.key.clone()], Some("membership, not causality")), event_node(self, e), true));
            }
        } else if let Some(e) = self.ev(id) {
            let me = id.to_string();
            out.push((edge(&me, &format!("session:{}", session_of(e)), "belongs_to", "observed", "native-session", vec!["native_membership".into()], vec![e.key.clone()], Some("membership, not causality")), session_node(self, e), false));
            // observations of one logical call share a scoped native id
            let nid = native_id(e);
            if !nid.is_empty() {
                for &i in self.by_native.get(&nid).into_iter().flatten() {
                    let o = &self.events[i];
                    if o.key == e.key || session_of(o) != session_of(e) {
                        continue;
                    }
                    let (a, b) = if e.kind.ends_with("requested") && !o.kind.ends_with("requested") { (e, o) } else if o.kind.ends_with("requested") && !e.kind.ends_with("requested") { (o, e) } else if e.key < o.key { (e, o) } else { (o, e) };
                    let (kind, lim) = if a.kind.ends_with("requested") && !b.kind.ends_with("requested") { ("completes", Some("correlated result of the same call; not proof of exact file effects")) } else { ("same_action", Some("distinct observations are kept, not merged")) };
                    out.push((edge(&format!("event:{}", a.key), &format!("event:{}", b.key), kind, "observed", "same-native-call-id", vec!["same_scoped_native_id".into()], vec![a.key.clone(), b.key.clone()], lim), event_node(self, o), std::ptr::eq(a, o)));
                }
            }
            if e.kind == "file.edit.requested" {
                for t in e.payload["targets"].as_array().into_iter().flatten() {
                    if let Some(p) = t["rel_path"].as_str() {
                        out.push((edge(&me, &format!("file:{p}"), "targets", "observed", "recorded-target", vec!["intended_target".into()], vec![e.key.clone()], Some("intended target, not proof of a successful change")), file_node(self, p), false));
                    }
                }
            }
            if e.kind.starts_with("file.edit") {
                if let Some(p) = self.nearest_prompt(e) {
                    out.push((
                        edge(&me, &format!("event:{}", p.key), "task_context", "inferred", "G-TC1", vec!["nearest_preceding_user_message_in_session".into()], vec![p.key.clone()], Some("temporal adjacency within one session; not proof that the prompt caused this action")),
                        event_node(self, p),
                        false,
                    ));
                }
            }
            // current changes whose recorded evidence points at this event (separate from the historical effect)
            for f in &self.cmp.files {
                for (i, h) in f.hunks.iter().enumerate() {
                    for (ed, _) in claim_edges(&format!("hunk:{}#{i}", f.path), &h.claims).into_iter().filter(|(ed, _)| ed.evidence == [e.key.clone()]) {
                        out.push((ed, hunk_node(self, &f.path, i), true));
                    }
                }
            }
            if e.kind == "message.user" {
                for a in self.events.iter().filter(|a| a.kind.starts_with("file.edit") && a.stream_id == e.stream_id && self.nearest_prompt(a).is_some_and(|p| p.key == e.key)) {
                    out.push((
                        edge(&format!("event:{}", a.key), id, "task_context", "inferred", "G-TC1", vec!["nearest_preceding_user_message_in_session".into()], vec![e.key.clone()], Some("temporal adjacency within one session; not proof that the prompt caused this action")),
                        event_node(self, a),
                        true,
                    ));
                }
            }
        }
        out.sort_by(|a, b| (a.0.kind, &a.1.id, a.2).cmp(&(b.0.kind, &b.1.id, b.2)));
        out.dedup_by(|a, b| a.0 == b.0 && a.1.id == b.1.id);
        out
    }
}

/// Bounded breadth-first exploration from `root`.
pub fn explore(events: &[EventRow], cmp: &Comparison, toplevel: &Path, root: Root, depth: usize) -> Result<Graph> {
    let depth = depth.clamp(1, MAX_DEPTH);
    let mut by_key = BTreeMap::new();
    let mut by_native: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, e) in events.iter().enumerate() {
        by_key.insert(e.key.as_str(), i);
        let n = native_id(e);
        if !n.is_empty() {
            by_native.entry(n).or_default().push(i);
        }
    }
    let mut ctx = Ctx { events, by_key, by_native, cmp, worktree: toplevel.to_string_lossy().into_owned(), root_id: String::new() };
    let root_node = match root {
        Root::Hunk { path, index } => {
            let f = cmp.files.iter().find(|f| f.path == path).ok_or_else(|| Error::Invalid(format!("{path} has no change in the current comparison")))?;
            if index >= f.hunks.len() {
                return Err(Error::Invalid(format!("{path} has {} hunk(s); hunk {} does not exist", f.hunks.len(), index + 1)));
            }
            hunk_node(&ctx, &path, index)
        }
        Root::File { path } => {
            if !cmp.files.iter().any(|f| f.path == path) && !events.iter().any(|e| e.kind == "file.edit.requested" && e.payload["targets"].as_array().into_iter().flatten().any(|t| t["rel_path"].as_str() == Some(path.as_str()))) {
                return Err(Error::Invalid(format!("{path} has neither a current change nor a recorded edit target")));
            }
            file_node(&ctx, &path)
        }
        Root::Event { key } => {
            if key.len() < 8 {
                return Err(Error::Invalid("an event key prefix needs at least 8 characters".into()));
            }
            let hits: Vec<&EventRow> = events.iter().filter(|e| e.key.starts_with(&key)).collect();
            match hits.as_slice() {
                [e] => event_node(&ctx, e),
                [] => return Err(Error::Invalid("no such event in this checkout".into())),
                _ => return Err(Error::Invalid("event key prefix is ambiguous; use more characters".into())),
            }
        }
    };
    ctx.root_id = root_node.id.clone();
    let mut g = Graph { root: root_node.id.clone(), comparison_id: cmp.id.clone(), depth, nodes: vec![root_node.clone()], edges: vec![], truncated: vec![], gaps: vec![] };
    let mut seen: BTreeSet<String> = BTreeSet::from([root_node.id.clone()]);
    let mut edge_keys: BTreeSet<(String, String, &'static str)> = BTreeSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::from([(root_node.id.clone(), 0)]);
    let mut frontier = 0usize;
    'bfs: while let Some((id, d)) = queue.pop_front() {
        if d >= depth {
            let beyond = ctx.neighbors(&id).iter().any(|(e, n, _)| !edge_keys.contains(&(e.from.clone(), e.to.clone(), e.kind)) || !seen.contains(&n.id));
            if beyond {
                frontier += 1;
            }
            continue;
        }
        let nb = ctx.neighbors(&id);
        let total = nb.len();
        for (i, (e, n, _inverse)) in nb.into_iter().enumerate() {
            if i >= MAX_DEGREE {
                g.truncated.push(format!("degree_limit: {id} has {} more relation(s) not shown (expand from that node)", total - MAX_DEGREE));
                break;
            }
            let k = (e.from.clone(), e.to.clone(), e.kind);
            if !edge_keys.contains(&k) {
                if g.edges.len() >= MAX_EDGES {
                    g.truncated.push(format!("edge_limit: stopped at {MAX_EDGES} edges"));
                    break 'bfs;
                }
                edge_keys.insert(k);
                g.edges.push(e);
            }
            if seen.insert(n.id.clone()) {
                if g.nodes.len() >= MAX_NODES {
                    g.truncated.push(format!("node_limit: stopped at {MAX_NODES} nodes"));
                    seen.remove(&n.id);
                    // the edge to an unlisted node is dropped to keep the result self-consistent
                    g.edges.pop();
                    break 'bfs;
                }
                let mut n = n;
                n.distance = d + 1;
                g.nodes.push(n.clone());
                queue.push_back((n.id, d + 1));
            }
        }
    }
    if frontier > 0 {
        g.truncated.push(format!("depth_limit: {frontier} node(s) at depth {depth} have further relations; explore from them with --event or a larger --depth (max {MAX_DEPTH})"));
    }
    g.truncated.sort();
    g.truncated.dedup();
    // explicit gaps: what the graph does not claim
    let has = |k: &str| g.edges.iter().any(|e| e.kind == k);
    if has("current_attribution") {
        g.gaps.push("No before/after file state is recorded, so continuity between the recorded effect and the current change is not proven. Attribution stays inferred.".into());
    }
    if g.nodes.iter().any(|n| n.kind == "hunk") && !has("current_attribution") && !has("content_match") && !has("file_candidate") {
        g.gaps.push("Unknown: no supported evidence links this change to a recorded action. Absence of an edge is not evidence of no relationship.".into());
    }
    if g.edges.iter().any(|e| e.competing) {
        g.gaps.push("Competing candidates: several recorded actions are compatible with the same change. None is preferred by time, order or provider.".into());
    }
    g.gaps.push("No verification relation is shown: a successful command is not treated as verifying any state.".into());
    Ok(g)
}

impl Root {
    /// Root for a node id of an existing graph; sessions are hubs and cannot be a root.
    pub fn from_node_id(id: &str) -> Option<Root> {
        if let Some(rest) = id.strip_prefix("hunk:") {
            let (path, idx) = rest.rsplit_once('#')?;
            return Some(Root::Hunk { path: path.to_string(), index: idx.parse().ok()? });
        }
        if let Some(path) = id.strip_prefix("file:") {
            return Some(Root::File { path: path.to_string() });
        }
        id.strip_prefix("event:").map(|key| Root::Event { key: key.to_string() })
    }
}

/// One line of the relation tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// index into `Graph::edges`
    pub edge: usize,
    pub indent: usize,
    /// node on the other side of the edge, as seen from the parent
    pub other: String,
    /// the edge is traversed against its stored direction
    pub inverse: bool,
    /// the node is already placed elsewhere in the tree (or is not on a shortest route): not expanded here
    pub cross_ref: bool,
}

pub fn node_label(g: &Graph, id: &str) -> String {
    g.nodes.iter().find(|n| n.id == id).map_or_else(|| id.to_string(), |n| format!("{} [{}] {}", n.kind, n.state, n.label))
}

pub fn status_word(status: &str) -> &'static str {
    if status == "observed" {
        "Observed"
    } else {
        "Inferred"
    }
}

/// Deterministic relation tree: each stored edge appears once, each node is expanded once, so cycles
/// terminate; only shortest-route edges recurse, the others are cross references.
pub fn rows(g: &Graph) -> Vec<Row> {
    let dist: BTreeMap<&str, usize> = g.nodes.iter().map(|n| (n.id.as_str(), n.distance)).collect();
    let mut out = Vec::new();
    let mut shown: BTreeSet<&str> = BTreeSet::from([g.root.as_str()]);
    let mut printed: BTreeSet<usize> = BTreeSet::new();
    fn walk<'a>(g: &'a Graph, dist: &BTreeMap<&str, usize>, id: &'a str, indent: usize, shown: &mut BTreeSet<&'a str>, printed: &mut BTreeSet<usize>, out: &mut Vec<Row>) {
        let mut es: Vec<usize> = (0..g.edges.len()).filter(|i| g.edges[*i].from == id || g.edges[*i].to == id).collect();
        es.sort_by(|a, b| (g.edges[*a].kind, &g.edges[*a].from, &g.edges[*a].to).cmp(&(g.edges[*b].kind, &g.edges[*b].from, &g.edges[*b].to)));
        for i in es {
            if !printed.insert(i) {
                continue;
            }
            let e = &g.edges[i];
            let (other, inverse) = if e.from == id { (e.to.as_str(), false) } else { (e.from.as_str(), true) };
            let tree_edge = dist.get(other).copied() == dist.get(id).map(|d| d + 1);
            let first = tree_edge && shown.insert(other);
            out.push(Row { edge: i, indent, other: other.to_string(), inverse, cross_ref: !first });
            if first {
                walk(g, dist, other, indent + 1, shown, printed, out);
            }
        }
    }
    walk(g, &dist, &g.root, 0, &mut shown, &mut printed, &mut out);
    out
}

/// Deterministic text rendering of `rows`.
pub fn render(g: &Graph) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "Evidence graph  comparison {}  depth {}", &g.comparison_id[..g.comparison_id.len().min(16)], g.depth);
    let _ = writeln!(out, "root: {}", node_label(g, &g.root));
    for r in rows(g) {
        let e = &g.edges[r.edge];
        let pad = "  ".repeat(r.indent);
        let _ = writeln!(out, "{pad}{} {} [{}; {}]{}", if r.inverse { "<-" } else { "->" }, e.kind, status_word(e.status), e.rule, if e.competing { " (competing candidate)" } else { "" });
        if !e.reasons.is_empty() {
            let _ = writeln!(out, "{pad}   why: {}", e.reasons.join(", "));
        }
        if let Some(l) = e.limitation {
            let _ = writeln!(out, "{pad}   limit: {l}");
        }
        let _ = writeln!(out, "{pad}   {} {}", if r.cross_ref { "(cross reference)" } else { "o" }, node_label(g, &r.other));
    }
    for t in &g.truncated {
        let _ = writeln!(out, "truncated: {t}");
    }
    for gap in &g.gaps {
        let _ = writeln!(out, "gap: {gap}");
    }
    out
}
