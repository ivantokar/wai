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
