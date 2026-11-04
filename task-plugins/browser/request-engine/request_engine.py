#!/usr/bin/env python3
"""Codex Velocity bundled browser request engine: verified HTTP-first jobs.

No LLM calls, dependencies or browser process are used in API mode.
Browser mode requires the optional Playwright adapter.
Only execute workflows against systems you own or are authorized to automate.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
from typing import Any
from urllib import error, parse, request

MAX_STEPS = 24
MAX_RESPONSE_BYTES = 1024 * 1024
PLACEHOLDER = re.compile(r"\{\{(input|steps)\.([a-zA-Z0-9_.-]+)\}\}")
FIELD = re.compile(r"^[A-Za-z_][A-Za-z0-9_-]*$")
SAFE_METHODS = {"GET", "HEAD"}


class JobError(Exception):
    pass


class NoRedirect(request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def load_json(path: Path) -> dict:
    obj = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(obj, dict):
        raise JobError(f"{path.name} must be a JSON object")
    return obj


def normalize_origin(value: str) -> str:
    url = parse.urlsplit(value)
    if url.scheme not in ("http", "https") or not url.hostname:
        raise JobError("origin must be an explicit http(s) origin")
    if url.username or url.password or url.path not in ("", "/") or url.query or url.fragment:
        raise JobError("origin must not contain credentials, paths, query, or fragments")
    return f"{url.scheme}://{url.netloc.lower()}"


def allowed_url(origin: str, path: str) -> str:
    if not path.startswith("/") or path.startswith("//") or "\\" in path:
        raise JobError("request path must begin with a single /")
    url = origin + path
    parsed = parse.urlsplit(url)
    target = parse.urlsplit(origin)
    if parsed.scheme != target.scheme or parsed.netloc.lower() != target.netloc.lower():
        raise JobError("request escaped the authorized origin")
    if parsed.fragment:
        raise JobError("URL fragments are not supported")
    return url


def get_path(data: Any, dotted: str) -> Any:
    if not dotted or len(dotted) > 150:
        raise JobError("invalid data reference")
    cur = data
    for segment in dotted.split("."):
        if segment in ("__proto__", "prototype", "constructor") or not FIELD.fullmatch(segment):
            raise JobError("invalid data reference segment")
        if not isinstance(cur, dict) or segment not in cur:
            raise JobError(f"missing data reference: {dotted}")
        cur = cur[segment]
    return cur


def expand(value: Any, context: dict, *, url_component: bool = False) -> Any:
    if isinstance(value, str):
        full = PLACEHOLDER.fullmatch(value)
        if full:
            val = get_path(context[full.group(1)], full.group(2))
            if url_component:
                if not isinstance(val, (str, int, float, bool)):
                    raise JobError("URL interpolation requires scalar values")
                return parse.quote(str(val), safe="")
            return val
        def replace(match: re.Match) -> str:
            val = get_path(context[match.group(1)], match.group(2))
            if not isinstance(val, (str, int, float, bool)):
                raise JobError("interpolation requires a scalar")
            return parse.quote(str(val), safe="") if url_component else str(val)
        return PLACEHOLDER.sub(replace, value)
    if isinstance(value, list):
        return [expand(item, context, url_component=url_component) for item in value]
    if isinstance(value, dict):
        return {key: expand(item, context, url_component=url_component)
                for key, item in value.items()}
    return value


def validate_recipe(recipe: dict, authorized_origin: str) -> tuple[str, list[dict]]:
    if recipe.get("schema_version") != 1:
        raise JobError("unsupported recipe schema_version")
    origin = normalize_origin(recipe.get("origin", ""))
    if origin != normalize_origin(authorized_origin):
        raise JobError("recipe origin is not the explicitly authorized origin")
    steps = recipe.get("steps")
    if not isinstance(steps, list) or not 1 <= len(steps) <= MAX_STEPS:
        raise JobError(f"recipe requires 1-{MAX_STEPS} steps")
    ids = set()
    for step in steps:
        if not isinstance(step, dict) or not FIELD.fullmatch(str(step.get("id", ""))):
            raise JobError("step IDs must be simple names")
        if step["id"] in ids:
            raise JobError("duplicate step ID")
        ids.add(step["id"])
        if step.get("method", "GET").upper() not in {"GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"}:
            raise JobError("unsupported HTTP method")
        if not isinstance(step.get("path"), str):
            raise JobError("each step requires path")
        if not isinstance(step.get("extract", {}), dict):
            raise JobError("extract must be a map")
    return origin, steps


def verified(result: dict, checks: dict) -> None:
    if not isinstance(checks, dict) or not checks:
        raise JobError("recipe must contain nonempty verification rules")
    for field, rule in checks.items():
        actual = get_path(result, field)
        if isinstance(rule, dict):
            if not rule or set(rule) - {"equals", "type", "nonempty", "min", "max"}:
                raise JobError("invalid verification rule")
            if "type" in rule:
                kind = rule["type"]
                valid = {
                    "string": type(actual) is str,
                    "integer": type(actual) is int,
                    "number": type(actual) in (int, float),
                    "boolean": type(actual) is bool,
                    "object": type(actual) is dict,
                    "array": type(actual) is list,
                }.get(kind, False)
                if not valid:
                    raise JobError(f"verification failed for {field}: type")
            if "nonempty" in rule and rule["nonempty"] and not actual:
                raise JobError(f"verification failed for {field}: empty")
            if "equals" in rule and actual != rule["equals"]:
                raise JobError(f"verification failed for {field}: expected value")
            for constraint in ("min", "max"):
                if constraint in rule:
                    if type(actual) not in (int, float) or type(rule[constraint]) not in (int, float):
                        raise JobError("min/max verification requires numeric values")
                    if (constraint == "min" and actual < rule[constraint]) or (
                        constraint == "max" and actual > rule[constraint]
                    ):
                        raise JobError(f"verification failed for {field}: {constraint}")
        elif actual != rule:
            raise JobError(f"verification failed for {field}: expected value")


def request_step(origin: str, step: dict, context: dict, allow_write: bool) -> dict:
    method = step.get("method", "GET").upper()
    if method not in SAFE_METHODS and not allow_write:
        raise JobError(f"write operation {step['id']} requires --allow-write")
    path = expand(step["path"], context, url_component=True)
    url = allowed_url(origin, path)
    payload = expand(step.get("json"), context) if "json" in step else None
    if method in SAFE_METHODS and payload is not None:
        raise JobError("GET/HEAD cannot have a JSON body")
    body = None if payload is None else json.dumps(payload, separators=(",", ":")).encode()
    headers = {"Accept": "application/json", "User-Agent": "CodexVelocityRequestEngine/0.1"}
    if body is not None:
        headers["Content-Type"] = "application/json"
    header_env = step.get("headers_env", {})
    if not isinstance(header_env, dict):
        raise JobError("headers_env must be a map")
    for header, env_var in header_env.items():
        if not re.fullmatch(r"[A-Za-z0-9-]{1,64}", header):
            raise JobError("invalid HTTP header name")
        if header.lower() in {"host", "cookie", "content-length", "connection", "transfer-encoding"}:
            raise JobError("restricted HTTP header")
        if not isinstance(env_var, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", env_var):
            raise JobError("header environment variable must be a valid name")
        secret = os.environ.get(env_var)
        if not secret:
            raise JobError(f"missing required credential env variable: {env_var}")
        if "\n" in secret or "\r" in secret:
            raise JobError("invalid credential value")
        headers[header] = secret

    req = request.Request(url, data=body, method=method, headers=headers)
    opener = request.build_opener(NoRedirect)
    timeout = float(step.get("timeout_seconds", 20))
    if timeout <= 0 or timeout > 60:
        raise JobError("timeout_seconds must be between 0 and 60")
    try:
        try:
            response = opener.open(req, timeout=timeout)
        except error.HTTPError as exc:
            response = exc
        with response:
            status = response.status
            raw = response.read(MAX_RESPONSE_BYTES + 1)
    except error.URLError as exc:
        # Never echo raw URL or credentials to logs.
        raise JobError(f"HTTP request failed for step {step['id']}: {type(exc.reason).__name__}") from exc
    if len(raw) > MAX_RESPONSE_BYTES:
        raise JobError(f"response too large at step {step['id']}")
    expected_status = step.get("expect_status", 200)
    if not isinstance(expected_status, int) or not 100 <= expected_status <= 599:
        raise JobError("invalid expect_status")
    if status != expected_status:
        raise JobError(f"HTTP step {step['id']} returned {status}, expected {expected_status}")
    if not raw:
        response_json = {}
    else:
        try:
            response_json = json.loads(raw)
        except json.JSONDecodeError as exc:
            raise JobError(f"HTTP step {step['id']} did not return JSON") from exc
    extract = step.get("extract", {})
    result = {}
    for name, dotted in extract.items():
        if not FIELD.fullmatch(name) or not isinstance(dotted, str):
            raise JobError("invalid extract field")
        result[name] = get_path(response_json, dotted)
    return result


def api_run(recipe: dict, inputs: dict, origin: str, allow_write: bool) -> tuple[dict, list[dict]]:
    context = {"input": inputs, "steps": {}}
    history = []
    for step in recipe["steps"]:
        start = time.monotonic()
        fields = request_step(origin, step, context, allow_write)
        context["steps"][step["id"]] = fields
        history.append({"id": step["id"], "method": step.get("method", "GET").upper(),
                        "duration_ms": round((time.monotonic() - start) * 1000, 2),
                        "status": "verified_http"})
    output = expand(recipe.get("output", {}), context)
    if not isinstance(output, dict):
        raise JobError("output must resolve to a JSON object")
    return output, history


def browser_run(recipe_path: Path, recipe: dict, inputs: dict, origin: str, allow_write: bool = False) -> dict:
    journey = recipe.get("browser_journey")
    if not isinstance(journey, str) or not journey.endswith(".mjs"):
        raise JobError("browser_journey must be a local .mjs file")
    folder = recipe_path.parent.resolve()
    target = (folder / journey).resolve()
    if not target.is_relative_to(folder) or not target.is_file():
        raise JobError("browser_journey must be a file inside recipe directory")
    adapter = Path(__file__).with_name("browser_adapter.mjs")
    args = ["node", str(adapter), "--origin", origin, "--journey", str(target)]
    if allow_write:
        args.append("--allow-write")
    result = subprocess.run(
        args,
        input=json.dumps(inputs), capture_output=True, text=True, timeout=100,
        check=False,
    )
    if result.returncode:
        raise JobError("browser adapter failed; check Playwright installation or journey")
    if len(result.stdout) > MAX_RESPONSE_BYTES:
        raise JobError("browser adapter result too large")
    data = json.loads(result.stdout)
    if not isinstance(data, dict):
        raise JobError("browser journey must return an object")
    return data


def run(recipe_path: Path, inputs: dict, authorized_origin: str, mode: str,
        allow_write: bool) -> dict:
    recipe = load_json(recipe_path)
    origin, steps = validate_recipe(recipe, authorized_origin)
    recipe = dict(recipe, steps=steps)
    start = time.monotonic()
    history = []
    actual_mode = mode
    if mode == "browser":
        if not allow_write and any(step.get("method", "GET").upper() not in SAFE_METHODS for step in steps):
            raise JobError("browser mode for a mutating recipe requires --allow-write")
        output = browser_run(recipe_path, recipe, inputs, origin, allow_write)
    elif mode == "api":
        output, history = api_run(recipe, inputs, origin, allow_write)
    elif mode == "hybrid":
        try:
            output, history = api_run(recipe, inputs, origin, allow_write)
            actual_mode = "api"
        except JobError:
            if allow_write or any(step.get("method", "GET").upper() not in SAFE_METHODS for step in steps):
                raise JobError("hybrid will not replay a possibly committed write through browser fallback")
            output = browser_run(recipe_path, recipe, inputs, origin)
            actual_mode = "browser_fallback"
    else:
        raise JobError("mode must be api, browser, or hybrid")
    verified(output, recipe.get("verify"))
    digest = hashlib.sha256(json.dumps(output, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    return {
        "job": recipe.get("id", recipe_path.stem), "status": "VERIFIED",
        "mode_requested": mode, "mode_executed": actual_mode,
        "result": output, "evidence_sha256": digest,
        "step_events": history, "elapsed_ms": round((time.monotonic() - start) * 1000, 2),
        "model_calls": 0,
    }


def save_private_json(path: Path, payload: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(path, flags, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as file:
        json.dump(payload, file, indent=2)
        file.write("\n")
    if os.name == "posix":
        os.chmod(path, 0o600)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--recipe", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--allow-origin", required=True, help="Must exactly match recipe origin")
    parser.add_argument("--mode", choices=["api", "browser", "hybrid"], default="api")
    parser.add_argument("--allow-write", action="store_true", help="Explicitly permit POST/PUT/PATCH/DELETE")
    parser.add_argument("--out", type=Path, help="Write verified job output JSON")
    args = parser.parse_args()
    try:
        result = run(args.recipe.resolve(strict=True), load_json(args.input),
                     args.allow_origin, args.mode, args.allow_write)
        if args.out:
            save_private_json(args.out, result)
        print(json.dumps(result))
        return 0
    except (JobError, OSError, ValueError, json.JSONDecodeError, subprocess.TimeoutExpired) as exc:
        print(json.dumps({"status": "FAILED", "error": str(exc)[:240], "model_calls": 0}),
              file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
