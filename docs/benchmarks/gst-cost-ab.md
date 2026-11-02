# GST reconciliation cost benchmark (synthetic, no portal activity)

Goal: measure whether native deterministic functions reduce the **AI token cost
per correctly completed task by more than 50%**, compared to unmodified Codex
tool selection for the exact same task. No savings are claimed until actual
task receipts and correct results are compared.

Both runs use GPT-5.6 Luna, same machine, same sample files and the **same
prompt**. Native reconciliation now returns all discrepancy-category totals but
only 5 example mismatches by default, reducing the result returned to the AI. Only the workspace_batch feature flag changes.

## 1. Get benchmark and rebuild

    cd ~/Downloads/codex-upstream-38234
    git status -sb
    git fetch origin
    git switch --track origin/experiment/gst-cost-benchmark
    cd codex-rs
    cargo test -p codex-core --lib business_functions -j 2
    cargo test -p codex-tui --lib chatwidget::task_cost::tests -j 2
    cargo build -p codex-cli --bin codex -j 2

If that branch is already checked out locally, use git switch (without
--track), then git pull --ff-only. Never reset/discard local edits.

Tests should report 4 native GST tests and 6 accounting tests. Stop if
compilation fails or tests are filtered to zero.

## 2. Generate a realistic local data set

    python3 ~/Downloads/codex-upstream-38234/scripts/benchmarks/gst_reconcile.py generate \
      --out ~/Downloads/codex-playground/gst-benchmark

The generator creates two fictional October 2026 normalized CSV registers with
720 and 719 invoice entries. The gold record lives at:

    ~/Downloads/codex-playground/gst-benchmark_expected.json

That is outside Codex's task cwd, to keep the answer out of model context.

Ground truth (for evaluation AFTER each task):
- 706 matched invoice identities with equal taxable amounts
- 6 invoices missing in comparison
- 5 invoices missing in books
- 8 taxable-value mismatches
- 19 total mismatches
- Books taxable value: INR 355722.80
- Comparison taxable value: INR 354048.28

These are synthetic, normalized financial records, NOT genuine GSTR-2B data.

## 3. Baseline run (ordinary tools)

Run in a **real interactive terminal**, not a heredoc:

    cd ~/Downloads/codex-playground/gst-benchmark
    bash ~/Downloads/codex-upstream-38234/scripts/codex-velocity.sh \
      -c 'features.lite_workspace_batch=false'

Start a NEW Codex conversation and paste the task below verbatim. Do not give
the expected answer or any native-tool hints.

## 4. Optimized run (native business functions enabled)

Exit Codex, start another NEW Codex conversation, same working directory:

    cd ~/Downloads/codex-playground/gst-benchmark
    bash ~/Downloads/codex-upstream-38234/scripts/codex-velocity.sh \
      -c 'features.lite_workspace_batch=true'

Paste the EXACT SAME task text. The agent can discover the native functions
and decide how to apply them; no fixed workflow or mandatory tool-call order.

## Shared task prompt (copy exactly in both runs)

    Reconcile books_purchase_register.csv with gstr2b_normalized_example.csv
    for October 2026. Report the exact number of matched invoices, missing in
    comparison, missing in books, taxable value mismatches, and total mismatches.
    Report both taxable value totals in INR and show up to five example
    discrepancies. Read only those two CSV files. Do not create or modify any
    files, run government portal operations, file a return, or present this as
    tax-law compliance validation. Give the answer concisely.

## 5. Collect receipts (keep OUTSIDE task directory)

After the baseline task completes, in a separate terminal:

    mkdir -p ~/Downloads/codex-playground/gst-benchmark-results
    cp "$(ls -t ~/.codex-source-dev/task-costs/*.json | head -n 1)" \
      ~/Downloads/codex-playground/gst-benchmark-results/baseline.json

After the optimized task completes:

    cp "$(ls -t ~/.codex-source-dev/task-costs/*.json | head -n 1)" \
      ~/Downloads/codex-playground/gst-benchmark-results/native.json

Do not execute these two copy commands back-to-back. Each must be run
immediately after its corresponding task. Both receipts must have
different task_id values and non-empty responses arrays.

Compare the actual recorded costs:

    python3 ~/Downloads/codex-upstream-38234/scripts/benchmarks/gst_reconcile.py compare \
      --baseline ~/Downloads/codex-playground/gst-benchmark-results/baseline.json \
      --native ~/Downloads/codex-playground/gst-benchmark-results/native.json

**Cost reduction (%) = 100 * (baseline - native) / baseline.**
Over 50% qualifies only when BOTH runs return the correct ground-truth
numbers, the response-level receipts contain complete data, and the models,
pricing tier, context and authentication are equivalent.

Report *input tokens, cached input tokens, output tokens, response count,
elapsed time, and cost*. A cached-input difference can substantially affect
the cost comparison. Repeat each arm at least 3 times, alternating order,
before claiming a stable result.

## Engineering interpretation

If native GST processing is correct but savings miss 50%, inspect what cost
dominates:
- Large first-turn system/tool schemas -> reduce model-visible tool surface.
- Too many model responses -> use one bounded native reconciliation result.
- Repeated full CSV copies -> keep CSV inside deterministic tools; send back
  only counts and at most 5 examples to the model.
- Uncached inputs -> investigate provider prefix cache hits.
- Large generated answers -> make response concise, without sacrificing accuracy.

This is a benchmark of *estimated API-rate-equivalent token cost*, not
ChatGPT subscription invoicing. We are NOT estimating ahead of completion:
actual per-response token usage is recorded, and published rates are applied.
