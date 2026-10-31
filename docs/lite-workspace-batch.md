# Codex Lite: native workspace_batch (experimental)

Opt-in, read-only batch inspection using Codex's existing executor filesystem. No
extra shell subprocess or intermediate model turn is required **within** the tool
call. The model still chooses and invokes the tool.

## Enable

From codex-rs after rebuilding:

```bash
cargo fmt --package codex-core
cargo build -p codex-cli --bin codex -j 2
cd ~/Downloads/codex-playground
~/Downloads/codex-dev.sh --no-daemon -c 'features.lite_workspace_batch=true'
```

This feature is **off by default**. The tool is available in direct mode or
nested inside Code Mode when enabled and permitted by the normal tool registry.

## Tool call example

```json
{
  "operations": [
    {"type": "list_directory", "path": "."},
    {"type": "read_file", "path": "runtime-test.txt", "start_line": 1, "max_lines": 15},
    {"type": "search_text", "path": "runtime-test.txt", "query": "CODEX_RUNTIME_WORKING"},
    {"type": "find_files", "path": ".", "suffix": ".txt", "max_results": 20}
  ]
}
```

The returned JSON contains per-operation successes, errors, and results.
Independent operations are run concurrently and their output order matches the
request. A failed item does not hide successful items.

## Limits and security

- Up to eight operations per invocation; no writes or arbitrary command execution.
- Paths must be relative to the current turn directory, with no parent traversal.
- Every read/list/walk uses the selected executor filesystem with its sandbox
  context. No direct std::fs reads or sandbox bypass.
- Text files capped at 256 KiB; read output capped at 40 lines, 240 characters
  per line; searches capped at 40 reported matches.
- Recursive walks bounded to depth 5, 80 directories and 800 entries. Do not
  follow directory symlinks.
- Works through the existing tool dispatch and permission/tool policy.
- The API is experimental. Git status, writes, command execution, and automatic
  model routing are **not yet implemented**.

## Local checks

```bash
cd ~/Downloads/codex-upstream-38234/codex-rs
cargo fmt --package codex-core --check
cargo test -p codex-core --lib denies_parent_and_absolute_paths
cargo test -p codex-core --lib output_limits_are_bounded
cargo build -p codex-cli --bin codex -j 2
```

Check a successful live tool invocation before claiming runtime or token
improvements. A batch reduces intermediate execution calls but does not
guarantee token savings: compare identical coding tasks including completion
quality, number of model requests and non-cached input/output tokens.
