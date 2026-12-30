#!/bin/sh
# Evaluation helper for testers (#27). Prints ONLY aggregate numbers for one checkout:
# no prompts, no paths, no code. Safe to paste into the evaluation form.
# Usage: scripts/eval-aggregate.sh [path-to-checkout]   (default: current directory; needs `wai` and python3)
set -eu
repo="${1:-.}"
wai -C "$repo" import >/dev/null 2>&1 || true
wai -C "$repo" changes --json | python3 -c '
import json, sys
c = json.load(sys.stdin)
hunks = [h for f in c["files"] for h in f["hunks"]]
def has(h, k): return any(x["claim"] == k for x in h["claims"])
print("files changed:                      ", len(c["files"]))
print("hunks:                              ", len(hunks))
print("hunks with an inferred attribution: ", sum(has(h, "current_attribution") for h in hunks))
print("hunks with only unknown:            ", sum(1 for h in hunks if h["unknown"]))
print("files with file-level context:      ", sum(1 for f in c["files"] if f.get("file_claims")))
'
