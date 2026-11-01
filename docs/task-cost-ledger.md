# Task AI token-cost receipts (experimental)

A Codex turn is the task boundary in this first release. Each model response
inside a turn contributes its reported token usage; deterministic tools add no
AI token charge. The TUI prints a cost/time receipt at turn completion,
interruption or failure and saves JSON under:

- $CODEX_HOME/task-costs/<thread-id>-<turn-id>.json
- If CODEX_HOME is unset: ~/.codex/task-costs/

The saved JSON includes task/turn ID, thread ID, status, model, execution time,
input tokens, cached input tokens, cache-write tokens, output tokens and cost in
**nano-USD** as a decimal integer string. Existing receipts aren't overwritten.

## Rates

The built-in prices are OpenAI API Standard, short-context, published
2026-11-01, for gpt-6-luna, gpt-6.1-sol, gpt-6.1-terra and gpt-6-astra.
Pricing is per 1 million tokens. Output includes reasoning tokens (do not
count reasoning again).

Override the catalog for custom models, Fast/Batch/Flex, long-context requests,
regional processing, or new tariffs:

    export CODEX_TASK_COST_PRICES='{"gpt-6-luna":{"input":100000,"cached":10000,"writes":125000,"output":500000}}'

Rates are integer **micro-USD per one million tokens**. An override replaces
the catalog; include every model expected in the session.

This produces a rate-calculated API-equivalent cost, not an actual ChatGPT
subscription invoice. It must not claim to capture paid third-party services.

## Known limitations

- Every Codex turn is treated as one task. Multi-turn workflows need a separate
  durable business task ID and are **not aggregated** yet.
- The TUI receives cumulative usage snapshots. Missing snapshots, changed
  model attribution or unknown prices yield **unavailable**, not invented zero.
- A model-switch during a task is deliberately marked unavailable because
  cumulative snapshots cannot reliably separate models by response.
- The built-in rate catalog assumes Standard short-context. Other modes need a
  matching explicit override.
- A turn resumed midway cannot guarantee complete historic usage.
- Receipts save only IDs, usage and timing, never tax documents or prompt text.

## Local test

    cd ~/Downloads/codex-upstream-38234
    git fetch origin
    git switch --track origin/feat/task-cost-ledger
    cd codex-rs
    cargo fmt --package codex-tui
    cargo test -p codex-tui task_cost -j 2
    cargo build -p codex-cli --bin codex -j 2

Then launch Codex normally with the desired model and finish one simple task.
The receipt appears after the task and in $CODEX_HOME/task-costs/.

Source: https://developers.openai.com/api/docs/pricing
