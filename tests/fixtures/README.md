# Fixtures

Trimmed, path-sanitized records from controlled runs of Codex 0.178.0 and Claude Code 2.1.353 on disposable repositories with synthetic content (see `research/m0.1/`). Native record structure and IDs are preserved; omitted: system/developer/instruction messages, token usage, API request blobs, account identifiers. The working directory is replaced by the token `__FX_CWD__`, substituted at test time. Byte fidelity of the original files is NOT preserved (records were re-serialized).
