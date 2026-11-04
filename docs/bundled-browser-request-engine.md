# Browser Request Engine: bundled Codex Velocity task plugin

**V1 scope:** Authorized HTTP request recording (metadata only), typed replay of
a verified request graph, optional Playwright UI execution/fallback, and an
API-vs-browser-vs-hybrid comparison. The plugin is included in the repository.
No plugin-store or marketplace installation is required. The API path needs
only Python 3.10+ standard library and never launches a browser or model.

## Architecture

- `record.mjs`: Playwright capture of request method, path, query **names**,
  header **names**, status and resource type. Explicitly **does not** record
  cookie/authorization values, query values, request body or response body.
- `request_engine.py`: controlled HTTP executor, sequential dependencies,
  environment-sourced credentials, exact-origin allowlisting, no redirects,
  JSON extraction and mandatory business-output validation.
- `browser_adapter.mjs`: optional Playwright browser execution using a
  trusted, local `.mjs` journey. Browser network traffic is constrained to
  the authorized origin. Non-GET/HEAD requests require `--allow-write`.
- `benchmark.py`: compare verified output hashes and subprocess wall time.
- `fixtures`: local read-only order report portal with both web UI and APIs.
- `scripts/velocity-browser.sh`: stable launcher Codex can run through its
  existing approval-controlled command tool.

**This is not automatic API reverse engineering**. Capturing request
metadata helps identify candidate endpoints and dependencies, but an
engineer or agent still needs to create and check a replay recipe. Rotating
CSRF tokens, MFA, server-side state and session lifecycle may require browser
execution or official APIs. Respect site terms and permission boundaries.

## Run the bundled example

From the source checkout:

```bash
cd ~/Downloads/codex-upstream-38234
git switch main
git pull --ff-only origin main
bash scripts/velocity-browser.sh fixture --port 8765
```

In another terminal (or via Codex's normal approved command tool):

```bash
cd ~/Downloads/codex-upstream-38234
bash scripts/velocity-browser.sh run \
  --recipe task-plugins/browser/request-engine/fixtures/recipe.json \
  --input task-plugins/browser/request-engine/fixtures/input.json \
  --allow-origin http://127.0.0.1:8765 \
  --mode api \
  --out /tmp/velocity-order-result.json
```

Expected verification values are: batch `batch_oct2026`, 17 orders, and
882000 net cents (INR 8,820.00). The engine reports `VERIFIED` only if the
result matches all recipe `verify` conditions. The input data is intentionally
a **synthetic local test fixture**, not real commercial transactions.

## Optional browser execution and recording

The plugin itself is bundled; **Playwright and Chromium are optional runtime
dependencies** for browser-only features. Provision them in the developer
environment (once, not at each job invocation):

```bash
cd ~/Downloads/codex-upstream-38234/task-plugins/browser/request-engine
npm install --no-save --no-package-lock playwright
npx playwright install chromium
```

With the local fixture server still running:

```bash
cd ~/Downloads/codex-upstream-38234
bash scripts/velocity-browser.sh run \
  --recipe task-plugins/browser/request-engine/fixtures/recipe.json \
  --input task-plugins/browser/request-engine/fixtures/input.json \
  --allow-origin http://127.0.0.1:8765 --mode browser

bash scripts/velocity-browser.sh record \
  --origin http://127.0.0.1:8765 \
  --journey "$(pwd)/task-plugins/browser/request-engine/fixtures/journey.mjs" \
  --out /tmp/velocity-redacted-capture.json
```

To record a manually performed, authorized browser session, replace
`--journey FILE` with `--manual`; a headful Chromium window appears and
capture stops when Enter is pressed. Use `--allow-write` only for specifically
authorized mutating workflows.

## Benchmark three modes on the same verified job

```bash
bash scripts/velocity-browser.sh benchmark \
  --recipe task-plugins/browser/request-engine/fixtures/recipe.json \
  --input task-plugins/browser/request-engine/fixtures/input.json \
  --allow-origin http://127.0.0.1:8765 \
  --rounds 3 \
  --out /tmp/velocity-browser-benchmark.json
```

The benchmark runs browser, API and hybrid modes separately, reports
elapsed subprocess wall time and compares evidence SHA-256 hashes. A report
only declares equal verified results if **every** run verifies the same
result. Without Playwright, browser runs fail rather than being fabricated.
CPU/RAM process-tree measurement is not yet included in V1; benchmark
timings alone cannot prove a CPU or memory reduction on real websites.

## Example replay recipe

```json
{
  "schema_version": 1,
  "id": "ecommerce.monthly-report",
  "origin": "https://your-authorized-service.example",
  "steps": [
    {
      "id": "lookup", "method": "GET",
      "path": "/api/reports/{{input.month}}",
      "headers_env": {"Authorization": "VELOCITY_REPORT_AUTH"},
      "extract": {"report_id": "data.id"}
    },
    {
      "id": "summary", "method": "GET",
      "path": "/api/reports/{{steps.lookup.report_id}}/summary",
      "headers_env": {"Authorization": "VELOCITY_REPORT_AUTH"},
      "extract": {"orders": "data.orders", "net_cents": "data.net_cents"}
    }
  ],
  "output": {
    "orders": "{{steps.summary.orders}}",
    "net_cents": "{{steps.summary.net_cents}}"
  },
  "verify": {
    "orders": {"type": "integer", "min": 0},
    "net_cents": {"type": "integer", "min": 0}
  }
}
```

Here `VELOCITY_REPORT_AUTH` must be set securely in the environment to the
full header value. Never put tokens/cookies in the recipe, in a CLI argument,
or in a recorded capture. Only explicitly allowed HTTP origins are contacted;
the `--allow-origin` value must match the recipe exactly.

State-changing API methods (POST, PUT, PATCH, DELETE) require `--allow-write`.
Do not automate payments, submissions, account changes or other consequential
writes without explicit user authorization. Hybrid mode refuses to retry a
possibly committed write in a browser, avoiding duplicate operations.

## Launch and monitor THROUGH Codex

Open your Codex Velocity terminal as usual. Tell Codex:

> Use the bundled browser.request-engine plugin to process the local
> `ecommerce.monthly-order-summary` fixture. Use normal approved
> `exec_command` to start the fixture through
> `scripts/velocity-job-status.sh start` and then run
> `scripts/velocity-browser.sh run` in API mode. Compare the result to the
> fixture recipe's verification rules, return its evidence hash and elapsed
> time, then check the background fixture process with native `velocity_jobs`.
> Keep the watcher running until I ask you to stop it. Don't install
> task plugins or call any model to periodically poll a running job.

Codex's native `velocity_jobs` controls status of the bundled checker.
Status monitoring itself makes zero LLM calls. The Codex turns required to
select, start or interpret a job still consume tokens. The request engine
also does not call the LLM while executing a verified recipe.

## Validation

```bash
cd ~/Downloads/codex-upstream-38234
python3 -m unittest discover \
  -s task-plugins/browser/request-engine/tests -p 'test_*.py' -v
```

Test coverage includes multi-step dependencies, equal verified output,
read-only enforcement, origin checking, and failed verification. GitHub
Actions runs these tests and syntax checks on `main`. Browser-mode
integration depends on a provisioned Chromium and is benchmarked separately.
