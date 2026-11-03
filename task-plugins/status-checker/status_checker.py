#!/usr/bin/env python3
"""Bundled, zero-LLM-token supervisor for Codex Velocity jobs.

A detached, low-duty watcher holds a job's status until explicitly stopped.
The checker never calls a model or a network API.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time
from typing import Any

INTERVAL_SECONDS = 1.0
HEARTBEAT_SECONDS = 3.0


def utc_now() -> str:
    return dt.datetime.now(dt.timezone.utc).isoformat()


def root() -> Path:
    home = Path(os.environ.get("CODEX_HOME") or (Path.home() / ".codex"))
    return home.expanduser().resolve() / "velocity-jobs"


def ensure_root() -> Path:
    base = root()
    base.mkdir(parents=True, exist_ok=True, mode=0o700)
    if os.name == "posix":
        base.chmod(0o700)
    return base


def job_dir(job_id: str) -> Path:
    if not job_id.startswith("job_") or len(job_id) != 36 or not all(
        c in "0123456789abcdef" for c in job_id[4:]
    ):
        raise ValueError("invalid job ID")
    folder = root() / job_id
    if not folder.is_dir() or folder.is_symlink():
        raise FileNotFoundError(f"unknown job: {job_id}")
    return folder


def save_status(folder: Path, record: dict[str, Any]) -> None:
    record["updated_at"] = utc_now()
    target = folder / "status.json"
    staged = folder / f".status.{os.getpid()}.tmp"
    fd = os.open(staged, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as file:
            json.dump(record, file, separators=(",", ":"), sort_keys=True)
            file.write("\n")
            file.flush()
            os.fsync(file.fileno())
        os.replace(staged, target)
    finally:
        staged.unlink(missing_ok=True)


def read_status(folder: Path) -> dict[str, Any]:
    return json.loads((folder / "status.json").read_text(encoding="utf-8"))


def emit(folder: Path, event: str, **fields: Any) -> None:
    fd = os.open(folder / "events.jsonl", os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    with os.fdopen(fd, "a", encoding="utf-8") as file:
        file.write(json.dumps({"time": utc_now(), "event": event, **fields}, separators=(",", ":")) + "\n")


def proc_identity(pid: int) -> str | None:
    """Linux /proc starttime distinguishes a PID after PID reuse."""
    if sys.platform != "linux":
        return None
    try:
        stat = Path(f"/proc/{pid}/stat").read_text(encoding="ascii")
        rest = stat[stat.rfind(")") + 2 :].split()
        if rest[0] == "Z":
            return None
        return rest[19]
    except (OSError, IndexError, ValueError):
        return None


def pid_alive(pid: int | None, identity: str | None) -> bool:
    if pid is None or pid < 2:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return False
    except OSError:
        return False
    if sys.platform == "linux":
        actual = proc_identity(pid)
        return actual is not None and (identity is None or actual == identity)
    return True


def owned_process(pid: int) -> bool:
    if pid < 2 or pid == os.getpid() or not pid_alive(pid, None):
        return False
    if os.name == "posix":
        try:
            return Path(f"/proc/{pid}").stat().st_uid == os.getuid()
        except OSError:
            return False
    return True


def begin(name: str, payload: dict[str, Any]) -> dict[str, Any]:
    if not name.strip() or len(name) > 100:
        raise ValueError("job name must have 1-100 non-whitespace characters")
    base = ensure_root()
    job_id = "job_" + secrets.token_hex(16)
    folder = base / job_id
    folder.mkdir(mode=0o700)
    record = {
        "schema_version": 1, "job_id": job_id, "name": name,
        "mode": payload["mode"], "job_state": "QUEUED",
        "monitor_state": "STARTING", "monitor_pid": None,
        "monitor_identity": None, "target_pid": None,
        "target_identity": None, "exit_code": None,
        "created_at": utc_now(), "ended_at": None,
        "updated_at": utc_now(), "status_source": "os_process",
    }
    save_status(folder, record)
    emit(folder, "QUEUED")
    monitor_log = open(folder / "monitor.log", "ab", buffering=0)
    try:
        watcher = subprocess.Popen(
            [sys.executable, "-u", str(Path(__file__).resolve()), "_daemon", job_id],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=monitor_log,
            start_new_session=(os.name == "posix"),
            creationflags=(getattr(subprocess, "DETACHED_PROCESS", 0) if os.name == "nt" else 0),
        )
        assert watcher.stdin is not None
        watcher.stdin.write((json.dumps(payload) + "\n").encode("utf-8"))
        watcher.stdin.close()
        watcher.stdin = None
    finally:
        monitor_log.close()
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        current = read_status(folder)
        if current["monitor_state"] == "ERROR":
            raise ValueError(current.get("monitor_error", "watcher failed to start"))
        if current["monitor_state"] != "STARTING":
            return status(job_id)
        if watcher.poll() is not None:
            raise ValueError("watcher exited before startup completed")
        time.sleep(0.05)
    raise ValueError("watcher did not acknowledge startup")


def daemon(job_id: str) -> None:
    folder = job_dir(job_id)
    record = read_status(folder)
    process: subprocess.Popen[bytes] | None = None
    try:
        data = json.loads(sys.stdin.readline())
        record["monitor_pid"] = os.getpid()
        record["monitor_identity"] = proc_identity(os.getpid())
        record["monitor_state"] = "RUNNING"
        if data["mode"] == "run":
            with open(folder / "stdout.log", "ab", buffering=0) as out, open(
                folder / "stderr.log", "ab", buffering=0
            ) as err:
                process = subprocess.Popen(
                    data["command"], cwd=data["cwd"], stdin=subprocess.DEVNULL,
                    stdout=out, stderr=err,
                    start_new_session=(os.name == "posix"),
                )
            record["target_pid"] = process.pid
            record["target_identity"] = proc_identity(process.pid)
            record["job_state"] = "RUNNING"
        elif data["mode"] == "attach":
            pid = int(data["pid"])
            if not owned_process(pid):
                raise ValueError("attach requires a living process owned by the current user")
            record["target_pid"] = pid
            record["target_identity"] = proc_identity(pid)
            record["job_state"] = "RUNNING"
        else:
            raise ValueError("unknown monitoring mode")
        save_status(folder, record)
        emit(folder, "RUNNING", target_pid=record["target_pid"])
        last_heartbeat = time.monotonic()
        while True:
            if (folder / "stop.request").exists():
                record["monitor_state"] = "STOPPED"
                save_status(folder, record)
                emit(folder, "MONITOR_STOPPED", job_state=record["job_state"])
                return
            if record["job_state"] == "RUNNING":
                if process is not None:
                    code = process.poll()
                    if code is not None:
                        record["job_state"] = "SUCCEEDED" if code == 0 else "FAILED"
                        record["exit_code"] = code
                        record["ended_at"] = utc_now()
                        save_status(folder, record)
                        emit(folder, record["job_state"], exit_code=code)
                elif not pid_alive(record["target_pid"], record["target_identity"]):
                    # An attached process is not our child. Exit code is unknowable.
                    record["job_state"] = "EXITED_UNKNOWN"
                    record["ended_at"] = utc_now()
                    save_status(folder, record)
                    emit(folder, "EXITED_UNKNOWN")
            if time.monotonic() - last_heartbeat >= HEARTBEAT_SECONDS:
                record["heartbeat_at"] = utc_now()
                save_status(folder, record)
                last_heartbeat = time.monotonic()
            time.sleep(INTERVAL_SECONDS)
    except Exception as exc:
        record["monitor_state"] = "ERROR"
        record["monitor_error"] = str(exc)[:300]
        save_status(folder, record)
        emit(folder, "MONITOR_ERROR", detail=str(exc)[:300])
        raise


def status(job_id: str) -> dict[str, Any]:
    record = read_status(job_dir(job_id))
    is_live = pid_alive(record["monitor_pid"], record["monitor_identity"])
    record["monitor_alive"] = is_live
    if record["monitor_state"] == "RUNNING" and not is_live:
        record["monitor_state"] = "LOST"
        if record["job_state"] == "RUNNING":
            record["job_state"] = "UNKNOWN_MONITOR_LOST"
    # Effective state is derived from OS identity, not stale persisted JSON.
    return record


def list_jobs() -> list[dict[str, Any]]:
    base = ensure_root()
    results = []
    for folder in sorted(base.iterdir()):
        if folder.is_dir() and not folder.is_symlink() and folder.name.startswith("job_"):
            try:
                results.append(status(folder.name))
            except (ValueError, OSError, KeyError, json.JSONDecodeError):
                continue
    return results


def stop(job_id: str) -> dict[str, Any]:
    folder = job_dir(job_id)
    previous = status(job_id)
    if previous["monitor_state"] in {"STOPPED", "LOST", "ERROR"}:
        return previous
    request = folder / "stop.request"
    fd = os.open(request, os.O_WRONLY | os.O_CREAT, 0o600)
    os.close(fd)
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        record = status(job_id)
        if record["monitor_state"] in {"STOPPED", "LOST", "ERROR"}:
            return record
        time.sleep(0.1)
    return status(job_id)


def tail(job_id: str, kind: str, lines: int) -> dict[str, Any]:
    # Strictly bounded tail; never dump unbounded tool output to a model.
    filename = {"stdout": "stdout.log", "stderr": "stderr.log", "events": "events.jsonl",
                "monitor": "monitor.log"}[kind]
    target = job_dir(job_id) / filename
    if not target.exists():
        return {"job_id": job_id, "source": kind, "lines": []}
    with target.open("rb") as file:
        file.seek(0, os.SEEK_END)
        size = file.tell()
        file.seek(max(0, size - 32_768))
        body = file.read(32_768).decode("utf-8", errors="replace")
    return {"job_id": job_id, "source": kind, "lines": body.splitlines()[-max(1, min(50, lines)):]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    start = commands.add_parser("start", help="run a command under detached supervision")
    start.add_argument("--name", required=True)
    start.add_argument("--cwd", default=os.getcwd())
    start.add_argument("command", nargs=argparse.REMAINDER)
    attach = commands.add_parser("attach", help="monitor an existing process owned by you")
    attach.add_argument("--name", required=True)
    attach.add_argument("--pid", type=int, required=True)
    commands.add_parser("list", help="all persisted job states")
    view = commands.add_parser("status", help="check a job without model calls")
    view.add_argument("job_id")
    ending = commands.add_parser("stop", help="stop the watcher, not the underlying job")
    ending.add_argument("job_id")
    logs = commands.add_parser("logs", help="read bounded job logs")
    logs.add_argument("job_id")
    logs.add_argument("--source", choices=["stdout", "stderr", "events", "monitor"], default="events")
    logs.add_argument("--lines", type=int, default=15)
    internal = commands.add_parser("_daemon", help=argparse.SUPPRESS)
    internal.add_argument("job_id")
    args = parser.parse_args()
    try:
        if args.operation == "start":
            command = args.command[1:] if args.command and args.command[0] == "--" else args.command
            if not command:
                raise ValueError("start requires a command after --")
            cwd = Path(args.cwd).expanduser().resolve(strict=True)
            if not cwd.is_dir():
                raise ValueError("cwd is not a directory")
            result = begin(args.name, {"mode": "run", "cwd": str(cwd), "command": command})
        elif args.operation == "attach":
            if not owned_process(args.pid):
                raise ValueError("attach requires a living process owned by the current user")
            result = begin(args.name, {"mode": "attach", "pid": args.pid})
        elif args.operation == "list":
            result = list_jobs()
        elif args.operation == "status":
            result = status(args.job_id)
        elif args.operation == "stop":
            result = stop(args.job_id)
        elif args.operation == "logs":
            result = tail(args.job_id, args.source, args.lines)
        elif args.operation == "_daemon":
            daemon(args.job_id)
            return 0
        else:
            parser.error("unsupported operation")
            return 2
        print(json.dumps(result, indent=2, sort_keys=True))
        return 0
    except (OSError, ValueError, KeyError, json.JSONDecodeError) as exc:
        print(json.dumps({"error": str(exc)}), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
