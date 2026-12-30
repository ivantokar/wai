# Developer evaluation protocol (issue #27)

Goal: find out whether Wai helps a developer understand a change made by an agent, on real work, and how often it is wrong. This is a small qualitative study, not a benchmark. Target: 3 to 5 developers who use Claude Code or Codex daily.

## Setup (10 minutes)

1. `brew install ivantokar/tap/wai`
2. In a repository they work in: `wai`. Accept registration and history import; agree to live capture only if comfortable (it adds hooks to the agent's configuration, and nothing is stored outside this machine).
3. Work normally for 3 to 5 days, with the agent making real changes.

## Tasks (each at least twice)

After an agent finishes a change, before committing:
- **A. Locate:** find the prompt and session behind one changed file using `wai` (Changes, then `s`). Note the time it took and whether the result was right.
- **B. Judge:** for 5 hunks, say what Wai showed (attributed / file context / unknown) and whether it was correct.
- **C. Review a commit:** open it in the Commits view; was the evidence plausible, missing or wrong?

## What to record (no code, no prompts, no paths)

| Measure | How |
| --- | --- |
| Time to locate the evidence for a change | stopwatch, with Wai vs. without (git log, agent transcript) |
| Share of hunks with usable attribution | `scripts/eval-aggregate.sh` plus the tester's judgement |
| Wrong attributions | count hunks where an *inferred* claim pointed at the wrong action |
| Wrong "unknown" | hunks marked unknown where the tester knows the agent wrote it |
| Inspect right after the agent stops | did evidence appear without running a manual import? |
| Friction | free text: what was confusing, slow or missing |

`scripts/eval-aggregate.sh [checkout]` prints only counts and is safe to share.

## Reporting

One row per tester in `docs/evaluation/results-YYYY-MM.md`: agent used, repository size class (small/medium/large), the numbers above, and quotes about friction (without project details). Update #27 with an aggregate summary. The result informs v0.2 scope; it does not need statistics.

## Ethics

Testers decide what leaves their machine. Wai itself sends nothing anywhere.
