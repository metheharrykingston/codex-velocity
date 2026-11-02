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
2026-11-01, for gpt-5.6-luna, gpt-6-luna, gpt-6.1-sol, gpt-6.1-terra and
gpt-6-astra.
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

## Local build and live validation

On an existing local checkout:

    cd ~/Downloads/codex-upstream-38234
    git status -sb
    git fetch origin
    git switch feat/task-cost-ledger
    git pull --ff-only origin feat/task-cost-ledger
    grep -n 'mod task_cost' codex-rs/tui/src/chatwidget.rs
    cd codex-rs
    cargo fmt --package codex-tui --check
    cargo test -p codex-tui --lib chatwidget::task_cost::tests -j 2
    cargo build -p codex-cli --bin codex -j 2

IMPORTANT: The test command must report **at least four** passing task-cost
tests, not "0 tests" with thousands filtered out. If it reports zero, the
local checkout is not using this source, or tests did not get compiled.

To launch with **GPT-5.6 Luna** for ChatGPT account authentication, even
if an older model is saved in the isolated Codex config, open a real
interactive terminal (no heredoc):

    cd ~/Downloads/codex-playground
    bash ~/Downloads/codex-upstream-38234/scripts/codex-velocity.sh \
      -c 'features.lite_workspace_batch=true'

This script launches the Rust executable from this checkout; it does not rely
on an older global `codex` install. The fork's core configuration also defaults
to `gpt-5.6-luna` when neither CLI nor user config specifies another model.
GPT-6 Luna may be selected explicitly with `--model gpt-6-luna` when the
account or API key is permitted to use it. A ChatGPT account that rejects that
model must not be forced to use it.
The script overrides an old saved default for this launch, while a deliberate
`--model` selection can still change models.

After one simple task, the TUI should show a receipt immediately after
completion, and JSON will be written to $CODEX_HOME/task-costs/ or
~/.codex-source-dev/task-costs/ by the launch script.

This does **not** guarantee an exact invoice charge when the account uses
a ChatGPT subscription rather than standard metered API pricing. A model
rejected before execution produces no reported token usage, so the receipt
correctly shows cost unavailable and zero observed tokens rather than an
invented zero-dollar invoice. GPT-5.6 Luna uses $0.20 input, $0.02 cached
input and $1.20 output per million tokens; its 30-minute cache-write rate
is $0.25 per million tokens. Higher-context bands require the correct pricing
configuration.

Source: https://developers.openai.com/api/docs/pricing
