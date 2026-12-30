# Non-functional measurements

Measured 2026-12-29 with `scripts/nfr.sh` (source: `examples/nfr_bench.rs`). Synthetic, deterministic Claude-style transcripts (prompt, agent text, shell command with result, and a structured edit every fifth turn) in a temporary directory, release build, one machine. **These are measurements of this build on this hardware, not guarantees or budgets.** Real histories differ in record size and mix. Linux numbers were not measured. Rerun the script to reproduce; pass record counts to change the scale (default 20000, 100000, 300000).

## What the measurements found and what changed

The first run (v0.0.2) exposed two scaling problems; both were fixed in the same change.

| measurement, 396k events | before | after |
| --- | --- | --- |
| search with no match | 874 ms | 9.5 ms |
| search, one common term | 1123 ms | 249 ms |
| first index build | 75.8 s | 12.8 s |
| "is anything new to index" check | 515 ms | 0 ms |

Cause: coverage and "pending events" were computed with anti-joins over the whole history on every search, so each query cost O(events) even when FTS matched nothing. The index now keeps a per-checkout high-water mark of the indexed event rowid (migration 5) and counts pending events with a range scan. The second finding was unbounded line buffering: a record larger than the 8 MiB limit was read into memory before being rejected. Records are now read in chunks, at most `limit + 1` bytes are held, and the rest is counted and discarded (unit test).

## Results after the changes

machine: Darwin arm64, Apple M4 Pro, rustc 1.96.0, wai 0.0.2

### 100000 records
| measurement | result |
| --- | --- |
| input | 100000 records, 45.9 MB |
| import | 18.74 s = 5341 records/s, 2.4 MB/s |
| events stored | 131950 (from 100100 new records) |
| database on disk | 137.0 MB, 1370 bytes per input record |
| re-import of the same file (resume, nothing new) | 0.155 s |
| peak memory, ingest | 53 MB |
| first index build | 2.55 s for 131950 events; index added 77.3 MB |
| index no-op check | 92.2 ms |
| search: one common term | p50 74.1 ms, p95 78.5 ms (20 hits) |
| search: two terms | p50 62.6 ms, p95 68.0 ms (20 hits) |
| search: phrase | p50 18.6 ms, p95 19.6 ms (20 hits) |
| search: kind filter (prompt) | p50 45.0 ms, p95 46.6 ms (20 hits) |
| search: file filter | p50 8.7 ms, p95 10.2 ms (20 hits) |
| search: date range | p50 54.8 ms, p95 56.9 ms (20 hits) |
| search: no match | p50 2.6 ms, p95 3.4 ms (0 hits) |
| load all events of the checkout | 0.25 s (131950 events) |
| changes: 50 changed files, matched against all evidence | 0.41 s (50 files) |
| graph depth 2 from one hunk | 0.073 s: 100 nodes, 112 edges, truncated 3 |
| graph depth 4 from one file | 0.062 s: 100 nodes, 103 edges, truncated 3 |
| peak memory, query/changes/graph | 383 MB |

### 300000 records
| measurement | result |
| --- | --- |
| input | 300000 records, 137.6 MB |
| import | 72.10 s = 4162 records/s, 1.9 MB/s |
| events stored | 395560 (from 300080 new records) |
| database on disk | 402.2 MB, 1341 bytes per input record |
| re-import of the same file (resume, nothing new) | 0.461 s |
| peak memory, ingest | 141 MB |
| first index build | 12.75 s for 395560 events; index added 217.9 MB |
| index no-op check | 360.9 ms |
| search: one common term | p50 249.2 ms, p95 259.1 ms (20 hits) |
| search: two terms | p50 219.0 ms, p95 232.5 ms (20 hits) |
| search: phrase | p50 63.0 ms, p95 65.1 ms (20 hits) |
| search: kind filter (prompt) | p50 152.6 ms, p95 157.8 ms (20 hits) |
| search: file filter | p50 30.6 ms, p95 51.1 ms (20 hits) |
| search: date range | p50 173.0 ms, p95 240.8 ms (20 hits) |
| search: no match | p50 9.5 ms, p95 10.3 ms (0 hits) |
| load all events of the checkout | 0.85 s (395560 events) |
| changes: 50 changed files, matched against all evidence | 1.21 s (50 files) |
| graph depth 2 from one hunk | 0.286 s: 100 nodes, 110 edges, truncated 3 |
| graph depth 4 from one file | 0.256 s: 100 nodes, 99 edges, truncated 3 |
| peak memory, query/changes/graph | 1123 MB |

### live capture (real processes)
| measurement | result |
| --- | --- |
| `wai capture`, 1 concurrent producer(s) | 400 calls in 2.0 s; p50 4.1 ms, p95 8.7 ms, max 18.7 ms; non-neutral or failed 0 |
| pending after capture | 400 inbox rows; database 0.5 MB |
| drain into evidence | 400 records in 0.06 s (6874/s); inbox now 0 |
| `wai capture`, 8 concurrent producer(s) | 800 calls in 0.6 s; p50 3.9 ms, p95 8.4 ms, max 173.4 ms; non-neutral or failed 0 |
| pending after capture | 800 inbox rows; database 0.8 MB |
| drain into evidence | 800 records in 0.11 s (7361/s); inbox now 0 |

### oversize record
| measurement | result |
| --- | --- |
| 4000 small records plus one 7 MiB record | 0.55 s, 4181 records read, diagnostics [] |
| longest stored prompt | 65536 bytes (the 7 MiB record is bounded, not stored whole) |
| peak memory | 54 MB |

## Memory of `changes` and graphs: what was tried (2026-12-30, v0.1.0 preparation)

The audit (#28) asked to bound memory in provenance and graph queries. Two approaches were implemented and measured on the same 396k-event synthetic checkout (50 changed files), on an otherwise idle machine:

| approach | `wai changes` time | peak memory |
| --- | --- | --- |
| load every event, every field (v0.0.4) | 1.14 s | 1,167 MB |
| compact load: only the event kinds the rules read, long prompt text capped (shipped) | 1.31 s | 1,173 MB |
| select events by changed path inside SQLite (`instr` over payloads; **not shipped**) | 26.45 s | 563 MB |

**Result of the first two approaches: not solved.** The compact load is correct and costs nothing, but every event kind is read by the rules. Selecting by path halves memory but is 20 times slower (it scans every payload).

**Third approach (shipped): a time window.** An uncommitted change cannot be explained by an action older than the commit its file was last changed in, so `changes` and the graph load only events after the oldest baseline commit of the changed files (minus one day of clock margin); a commit's own inspection loads only events from before the commit's parent baseline to the commit time. New files, untracked files and more than 64 paths load everything. Prompts of sessions that have an event in the window are kept so task context survives. A test proves that older evidence no longer explains a change. In the benchmark the baseline sits mid-history, so about half the events are loaded.

Measured in its own process (`NFR_CHANGES_ONLY=1`, 396k events, 50 changed files, one run each; the baseline commit date of the changed files varies):

| baseline commit of the changed files | events loaded | `changes` time | peak memory |
| --- | --- | --- | --- |
| older than all evidence (no effective window) | all | 2.3 s | 674 MB |
| mid-history (about half the events are older) | about half | 2.1 to 4.6 s (noisy) | 420 MB |
| recent (last quarter of the history) | about a quarter | 2.1 s | 269 MB |

So peak memory follows how much evidence is *newer than the changed files' last commit*, not the size of the retained history. The 1,123 MB figure of the audit also included the benchmark's own full loads of every event for the session overview, so the real `changes` peak without a window is 674 MB, and the earlier "1,173 MB" rows of this section are the whole query phase, not `changes`. Limits that remain: a change in a file whose last commit is old, a new file, or more than 64 files still loads everything (674 MB at 396k events); the graph and the Sessions view still hold all events in the process. Time is not worse than without the window (the extra `git log` per file is cheap here).

**Real histories (2026-12-30).** The maintainer's local Claude Code and Codex history (about 2.4 GB of files across all projects) was imported into a throwaway data directory. Per checkout it yields very few events, because most records are metadata or belong to other directories: 942 events for one repository, 2,747 for the largest (the Wai repository itself). `wai changes` on a repository with an uncommitted change took 0.06 s and 11 MB peak. The synthetic 396k-event set is about 150 times larger than the largest real checkout available, so the remaining unbounded cases (new files, old baselines, more than 64 files, graph, Sessions) have no demonstrated real-world impact yet; no schema change was made for them (issue #29 stays open as a scale item, to revisit when someone reports a large history).

What did improve in the same change: the Sessions view loads event keys only for events it does not display (0.76 s at 396k events), and `clear` / `remove` now scrub the database (see the privacy page).

## Reading the numbers

- **Ingest** is about 4,000 to 5,000 records/s (about 2 MB/s) in one thread, and peak memory stays low (53 MB at 100k records, 141 MB at 300k). The database is about 1.3 to 1.5 KB per input record, with the search index adding roughly another 0.55 KB per event.
- **Hook latency**: `wai capture` as a real process measured p50 about 3 ms and p95 about 7 ms, including with 8 concurrent producers; no call failed or returned a non-neutral answer; maximum observed 30 to 120 ms under contention. Inbox rows drain at about 7,000 records/s.
- **Search** is interactive up to about 100k events (tens of milliseconds, a common term costs more because every match is ranked). At about 400k events a common-term query takes about a quarter second.
- **Known limit: `changes` and the graph load every retained event of the checkout into memory.** At 396k events that is about 1.1 GB peak and 1.2 s for `wai changes`. This is fine for typical histories (peak 85 MB at 26k events, 383 MB at 132k) but will not scale to very large ones. A time-window bound was added in v0.1.0 preparation (674 to 269 MB depending on baseline age); see the section above.
- **Oversize**: one 7 MiB record among 4,000 small ones imports in about half a second at 55 MB peak memory; its prompt is stored bounded (64 KiB). The limit for a rejected record is 8 MiB; the 4 MiB in issue #5 was a candidate value and was not adopted.
- Not measured: Linux, a slow or network disk, a cold cache, very long single sessions, and memory of the TUI.
