#!/usr/bin/env bash
# Codex Velocity local TUI. ChatGPT authentication may reject GPT-6 Luna
# during rollout, so use the supported lower-cost GPT-5.6 Luna by default.
# An explicit --model argument can override this selection.
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$REPO_ROOT/codex-rs/target/debug/codex"
if [ ! -x "$BIN" ]; then
  echo "Codex binary missing. Build: cd '$REPO_ROOT/codex-rs' && cargo build -p codex-cli --bin codex -j 2" >&2
  exit 1
fi
export CODEX_HOME="${CODEX_HOME:-$HOME/.codex-source-dev}"
mkdir -p "$CODEX_HOME"
exec "$BIN" --no-daemon -c 'model="gpt-5.6-luna"' "$@"
