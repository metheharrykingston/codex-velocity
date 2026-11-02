# Task AI cost v2: per-response accounting

Source of truth is the upstream Responses API completion event. Codex core
carries the response ID, turn ID, selected model and provider-reported token
usage to the app server and TUI:

  ResponseEvent::Completed -> RawResponseCompleted -> TUI ledger -> completion receipt

Unlike cumulative ThreadTokenUsageUpdated snapshots, these records identify the
individual model request that consumed the tokens. This avoids attributing
usage from a previous task or a prior chat turn to the current one.

The ledger:
- Deduplicates on response_id within a turn.
- Separately prices each response using its model and the configured
  input, cached input, cache-write input, and output rates per million tokens.
- Uses integer nano-USD accounting; never double counts reasoning tokens.
- Applies published Standard long-context multipliers when a response has
  more than 272,000 input tokens (2x input categories, 1.5x output). An explicit
  CODEX_TASK_COST_PRICES override is treated as already containing the correct
  rates for that request.
- Snapshots the effective per-million rates in every response receipt so
  future pricing changes do not erase how the charge was calculated.
- Saves per-response IDs, models, usage, calculated price and final task sum in
  $CODEX_HOME/task-costs/<thread-id>-<turn-id>.json.
- Produces a receipt with unavailable cost if usage/model/pricing is missing,
  or a resumed turn may have unobserved earlier responses.
- Shows task duration and completion status independently from the price.

Note: This is a rate-calculated API-equivalent amount, NOT the amount actually
invoiced to a ChatGPT subscription user. Nonstandard processing tiers, long
context, residency uplifts, and changed model prices need correct rates.
Incomplete/failed API requests can consume tokens without delivering a
ResponseEvent::Completed; those cases still need incomplete-response telemetry
before these receipts can be used as financial billing records.

A single Codex turn is still the task boundary. Grouping several chat turns
under one GST filing business task ID is a separate feature, not implemented
here. A completed Codex turn does not prove a tax filing occurred.

Validation in the development checkout:

    cd ~/Downloads/codex-upstream-38234
    git fetch origin
    git switch --track origin/feat/response-accounting-native-functions
    cd codex-rs
    cargo test -p codex-tui --lib chatwidget::task_cost::tests -j 2
    cargo test -p codex-core --lib business_functions -j 2
    cargo build -p codex-cli --bin codex -j 2

Expect six accounting tests and three business-function tests. Run multiple
tasks in one conversation and verify that response IDs and token totals are
not carried into the next task. Keep the PR in draft until validated locally.
