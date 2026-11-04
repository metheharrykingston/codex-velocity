# Codex Velocity native job status integration

Codex Velocity includes a native tool named velocity_jobs. It exposes the
pre-bundled, persistent Job Status Checker directly to the model and Code Mode
without installing any external plugin.

## Responsibility and zero-model-token invariant

- Codex may call the tool to WATCH an existing local OS PID, LIST watches,
  read STATUS, fetch bounded LOGS, or STOP ONLY the watcher.
- After WATCH returns, a detached Python-stdlib process continues monitoring
  until explicitly stopped, including after the job exits.
- Monitoring/heartbeats make **zero AI/model requests**. Each separate Codex
  turn or tool decision may consume model tokens, however.
- The checker observes OS process state. SUCCEEDED means subprocess exit code
  zero; it is not proof of the job's business outcome.
- STOP does NOT kill the underlying process. Attached jobs ending without a
  known exit code report EXITED_UNKNOWN, not success.
- A watcher does not automatically resurrect after reboot or crash.
- Host-local scope only. It does not monitor remote/virtual executor PIDs.

## Security constraints

The native tool is intentionally NOT an arbitrary command launcher: there
is no command/script/path/shell field. To launch a job, Codex must use its
existing sandbox- and approval-aware exec_command tool to invoke the bundled
launcher. Doing that through Codex counts as using Codex to start the job,
not a manual terminal-only workflow.

The native tool's WATCH attaches only to a process owned by the local user,
enforced by the Python monitor's /proc ownership validation on Linux.
Native calls use the turn-configured CODEX_HOME for state. The plugin Python
script is embedded into codex-core at build time and materialized into the
restricted CODEX_HOME/velocity-runtime folder, rather than executing source
from an arbitrary user project directory.

Logs may contain sensitive output: request and interpret them only when
needed. STOP should be called only when the user requests stopping monitoring.

## Build & test

    cd ~/Downloads/codex-upstream-38234
    git fetch origin
    git switch --track origin/feat/codex-native-velocity-jobs
    cd codex-rs
    cargo test -p codex-core --lib velocity_jobs -j 2
    cargo build -p codex-cli --bin codex -j 2

If already on the branch, git switch without --track and pull --ff-only.
Expect 3 native-tool tests, plus the previous standalone monitor tests:

    cd ~/Downloads/codex-upstream-38234
    python3 -m unittest discover \
      -s task-plugins/status-checker/tests -p 'test_*.py' -v

## Run it THROUGH Codex itself

    cd ~/Downloads/codex-upstream-38234
    bash scripts/codex-velocity.sh

Copy this prompt into the interactive Codex CLI:

    Use your native velocity_jobs tool to list existing persistent watches.
    Then run this real local job with your normal approved exec tool:
    cargo test -p codex-core --lib business_functions -j 2
    in ~/Downloads/codex-upstream-38234/codex-rs, launching it via the
    bundled scripts/velocity-job-status.sh start --name "Codex core tests"
    --cwd ... -- cargo test ...
    Return the job_id. Then use native velocity_jobs status and logs to
    retrieve its actual state. Do not stop monitoring unless I ask.
    Do not claim completion merely because the watcher has started.

The normal command tool must handle approval/sandbox correctly. After
launch, native velocity_jobs can provide status without any manual polling
in a separate terminal. This native bridge does not yet provide a
continually updating TUI panel; a user can query statuses through Codex
as requested, while the watcher itself keeps monitoring for free.

## Native tool input examples

Only one JSON schema is exposed under the built-in name velocity_jobs:

    {"action":"list"}
    {"action":"watch","pid":12345,"name":"Existing owned job"}
    {"action":"status","job_id":"job_0123456789abcdef0123456789abcdef"}
    {"action":"logs","job_id":"job_0123456789abcdef0123456789abcdef","source":"events","lines":10}
    {"action":"stop","job_id":"job_0123456789abcdef0123456789abcdef"}

The job IDs shown here are format examples, not real jobs.

A LIST result includes bundled_launcher for an absolute local launcher path
where available. Native output limits include at most 25 most recent jobs
and 40 requested log lines, to avoid flooding model context.

## Important limitations

1. A watcher attached via WATCH cannot recover a PID's exit code.
   For a managed command with real exit-code capture, start the command
   using the bundled launcher through Codex's existing exec tool.
2. The CodeX CLI binary must be rebuilt after this branch is pulled.
3. This is still a subprocess-based monitor. It is not a Job Scheduler,
   semantic task verifier, cross-machine monitor, nor an auto-resuming agent.
4. Repeated model-based status queries still incur inference costs.
   The persistent checker itself does not.
5. The built-in launcher location is currently tied to the source checkout
   in the developer build. Packaging plugins for standalone distribution
   requires a separate asset-installation step.

## Next job

With this primitive, choose a complex real job, bundle the appropriate
task-specific scripts/BAT/shell automation into a different job plugin,
launch via Codex, and attach the watcher. Define the job's own evidence
checks so the supervisor can distinguish process exit from actual success.
