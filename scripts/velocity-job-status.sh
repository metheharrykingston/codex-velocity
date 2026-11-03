#!/usr/bin/env bash
# First-party bundled task plugin launcher; no installation and no model calls.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CODEX_HOME="${CODEX_HOME:-$HOME/.codex-source-dev}"
exec python3 "$ROOT/task-plugins/status-checker/status_checker.py" "$@"
