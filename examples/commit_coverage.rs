//! Evidence coverage of existing commits in a registered checkout (read-only).
//! Usage: cargo run --release --example commit_coverage -- <checkout> [max commits]
use wai::{git, provenance, storage};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let top = std::path::PathBuf::from(&a[1]);
    let max: usize = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(50);
    let loc = git::locate(&top).unwrap();
    let mut store = storage::Store::open(&storage::data_root().unwrap()).unwrap();
    let wt = store.register(&loc, false).expect("checkout must be registered").worktree_id;
    let (mut commits, mut hunks, mut cand, mut unknown, mut files, mut ctx) = (0, 0, 0, 0, 0, 0);
    for c in git::log(&loc.toplevel, max).unwrap() {
        let cmp = provenance::inspect_commit(&store, &wt, &loc.toplevel, &c.sha).unwrap();
        commits += 1;
        for f in &cmp.files {
            files += 1;
            ctx += !f.file_claims.is_empty() as usize;
            for h in &f.hunks {
                hunks += 1;
                cand += h.claims.iter().any(|k| k.claim == "historical_candidate") as usize;
                unknown += h.unknown as usize;
            }
        }
    }
    println!("commits {commits}, files {files}, hunks {hunks}: historical_candidate {cand}, unknown {unknown}; files with file-level context {ctx}");
}
