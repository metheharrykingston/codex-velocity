# Bundled Status Checker Task Plugin V1

This is a BUILT-IN task plugin in Codex Velocity, not a marketplace extension.
Python 3.10+ stdlib only. No pip installation, GPU or model API polling.

A detached watcher supervises a local command or an existing process. It
remains alive after the job exits until explicitly stopped. It sleeps one
second between observations and writes a heartbeat every three seconds.

## Meaning of status

- Managed subprocess with exit code 0: SUCCEEDED (process success only).
- Managed subprocess with nonzero code: FAILED, preserving the exit code.
- Attached process still alive: RUNNING.
- Attached process exited: EXITED_UNKNOWN, since exit code is not observable.
- Watcher missing unexpectedly: LOST, with UNKNOWN_MONITOR_LOST if job ran.
- Stopping the watcher does not kill the underlying job.
- Business-task success needs its own artifact/result verifier later.
- After reboot, persisted status remains, but watcher auto-restart is not yet implemented.

## Launch

From the checked-out repository:

    cd ~/Downloads/codex-upstream-38234
    bash scripts/velocity-job-status.sh list

The wrapper uses the same CODEX_HOME default as the Codex Velocity launcher:
$HOME/.codex-source-dev.

### Monitor an actual Codex test run

    cd ~/Downloads/codex-upstream-38234/codex-rs
    bash ../scripts/velocity-job-status.sh start \
      --name "codex core tests" --cwd "$PWD" -- \
      cargo test -p codex-core --lib business_functions -j 2

The output includes a job ID, monitor PID, target PID and live job state.
The monitor continues even if you close Codex or the launching terminal.

Then use the returned ID:

    bash ../scripts/velocity-job-status.sh status JOB_ID
    bash ../scripts/velocity-job-status.sh logs JOB_ID --source events --lines 15
    bash ../scripts/velocity-job-status.sh logs JOB_ID --source stderr --lines 20
    bash ../scripts/velocity-job-status.sh list

Stop the status checker, NOT the actual job:

    bash ../scripts/velocity-job-status.sh stop JOB_ID

### Attach to existing process

    bash scripts/velocity-job-status.sh attach --name "existing job" --pid 12345

Linux rejects PIDs owned by other users and verifies /proc starttime to
avoid confusing a reused PID with the original process. On non-Linux
platforms process identity checking is best effort.

## Persisted state and privacy

Each job stores local files under:

    $CODEX_HOME/velocity-jobs/<job_id>/
        status.json      # atomic updates and heartbeats
        events.jsonl     # lifecycle transitions
        stdout.log       # managed command stdout
        stderr.log       # managed command stderr
        monitor.log      # checker exceptions
        stop.request     # stop signal if requested

On POSIX systems the parent directory uses mode 0700 and files use 0600.
Logs can still contain confidential output. Do not send secrets in command
arguments, which can also be visible in shell history or OS process listings.
The watcher never copies command arguments into status.json.

The logs command returns a limited tail: at most 50 lines from 32 KiB.
This avoids dumping entire compilation logs into Codex model context.

## Meaning of zero-token

After startup the watcher makes zero LLM/model/API calls, consumes zero
model tokens and produces updates entirely through the operating system.
It does still consume a small amount of CPU, RAM and local disk I/O.
Codex model interactions to start the checker, request results or interpret
a result may consume tokens. A future native TUI status panel can inspect
the local status JSON without sending a model request.

## Codex integration and limitations

Codex can currently invoke this bundled plugin with its existing,
sandbox/approval-controlled command tool. No dynamic plugin installation
is required. The included task-plugins/registry.json is a catalog for the
future built-in task plugin resolver; it is not yet automatically read by
Codex ToolRegistry. A first-class jobs.* native tool and automatic
category-aware activation are NOT implemented in this V1.

Do not run privileged, destructive or external submission commands without
explicit authorization. Do not claim a watcher exists unless it returned
a real job ID and live monitor PID. A successful process exit code does not
prove that its business outcome is correct.

## Tests

    cd ~/Downloads/codex-upstream-38234
    python3 -m unittest discover \
      -s task-plugins/status-checker/tests -p 'test_*.py' -v

Four tests cover success, failure, persistence, live-process attachment,
and stopping the monitor without killing a job.

The next stage is a first-class Job Supervisor API for status/event
observation, approval checkpoints, semantic verification and recovery.
