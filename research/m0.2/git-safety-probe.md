# M0.2 safe Git probe — first results (partial)

git 2.52.0, macOS. Repo with hostile local config: `diff.external`, `diff.<driver>.textconv` via `.gitattributes`, `core.fsmonitor`, `core.pager` each set to a command that creates a marker file.

| Invocation | Helper executed? |
| --- | --- |
| `git diff` | yes: external diff, fsmonitor |
| `git diff --no-ext-diff --no-textconv` | **yes: fsmonitor** |
| hardened (below) for `diff --raw -z`, `status --porcelain=v2 -z --untracked-files=all`, `diff -U0` | no |

Hardened prefix that executed nothing and left `.git/index` byte-identical:

```
GIT_CONFIG_NOSYSTEM=1 GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 \
git --no-optional-locks --no-pager -c core.fsmonitor=false -c core.pager=cat \
    -c core.hooksPath=/dev/null -c diff.external= -c core.untrackedCache=false \
    -c protocol.allow=never <cmd> [--no-ext-diff --no-textconv --no-color]
```

Finding: `--no-ext-diff --no-textconv` alone is insufficient; `core.fsmonitor` must be disabled explicitly. Hostile filenames (space, newline) were handled correctly with `-z`.

Not yet tested: global `~/.gitconfig` hostile values (only repo-local tested), clean/smudge filters on `git status`, lazy-fetch/partial clone, linked worktrees, nested cwd, staged+unstaged same-file mapping, index byte verification after `git status` with racy-git refresh. M0.2 is therefore **not complete**.

## Second pass (same date)

Disposable repo with a baseline commit, one file with a staged change plus a further unstaged change, an untracked file, a nested directory and a linked worktree. Hardened prefix as above.

| Case | Result |
| --- | --- |
| Staged vs unstaged same file | Separate and correct: `diff --cached -U0` gives `@@ -2 +2 @@` (l2→STAGED); `diff -U0` gives `@@ -3,0 +4 @@` (+UNSTAGED). Line coordinates differ per comparison, so every selection must carry the comparison identity (A-09). |
| `status --porcelain=v2 -z` | `MM` for the file, `? untracked.txt` correctly separate. |
| Nested cwd | `rev-parse --show-toplevel/--git-dir/--git-common-dir` give the root; `--git-common-dir` printed relative (`../../.git`) from a subdirectory → must be resolved against cwd. |
| Linked worktree | distinct toplevel and `--git-dir` (`.git/worktrees/<name>`), shared `--git-common-dir`. |
| Index bytes | `.git/index` byte-identical after hardened `status` and `diff` (and after plain `status` in this small case). |
| `-c diff.external=` (empty) without `--no-ext-diff` | **Fails closed** with `external diff died`. Always pass `--no-ext-diff`. |

Inconclusive (do not claim safe): clean/smudge filter execution (marker never fired even for plain `git status`, probably stat-based skipping), hostile *global* config (marker did not fire for plain `git diff` either, so the test did not demonstrate a vulnerability to defend against), partial-clone lazy fetch.

## Conclusion for M0.3

Allowlist for the Git adapter: `diff`, `diff --cached`, `status --porcelain=v2 -z`, `rev-parse`, `ls-files -z`, `cat-file`, always with the hardened prefix and `--no-ext-diff --no-textconv`. Anything involving filters, lazy fetch or a failing probe is reported as a labeled partial/unsupported comparison (fail closed). Filter and global-config adversarial tests remain a test-suite requirement for M1, not a blocker for the contract.
