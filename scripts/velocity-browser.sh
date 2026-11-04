#!/usr/bin/env bash
# Bundled task-plugin launcher. No task-time installation or model polling.
set -euo pipefail
ROOT="$(cd "$(dirname "\${BASH_SOURCE[0]}")/.." && pwd)"
BASE="$ROOT/task-plugins/browser/request-engine"
export CODEX_HOME="\${CODEX_HOME:-$HOME/.codex-source-dev}"
if [ "$#" -eq 0 ]; then
  echo "Usage: $0 {run|record|benchmark|fixture} [options]" >&2
  exit 2
fi
ACTION="$1"; shift
case "$ACTION" in
  run) exec python3 "$BASE/request_engine.py" "$@" ;;
  record) exec node "$BASE/record.mjs" "$@" ;;
  benchmark) exec python3 "$BASE/benchmark.py" "$@" ;;
  fixture) exec python3 "$BASE/fixtures/mock_portal.py" "$@" ;;
  *) echo "Unsupported action: $ACTION" >&2; exit 2 ;;
esac
