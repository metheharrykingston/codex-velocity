#!/usr/bin/env python3
"""Compare verified API, Playwright browser and hybrid execution.

Run against the SAME authorized read-only recipe and input. Browser tests are
reported as unavailable if Playwright/Chromium is not provisioned.
"""
from __future__ import annotations
import argparse
import json
import statistics
import subprocess
import sys
import time
from pathlib import Path


def measure(engine: Path, mode: str, recipe: Path, inputs: Path, origin: str,
            rounds: int) -> dict:
    runs = []
    for _ in range(rounds):
        args = [sys.executable, str(engine), "--recipe", str(recipe), "--input",
                str(inputs), "--allow-origin", origin, "--mode", mode]
        start = time.perf_counter()
        try:
            proc = subprocess.run(args, capture_output=True, text=True, timeout=120)
        except subprocess.TimeoutExpired:
            runs.append({"verified": False, "reason": "timeout", "wall_ms": 120000})
            break
        elapsed = round((time.perf_counter() - start) * 1000, 2)
        if proc.returncode:
            runs.append({"verified": False, "reason": "engine_error", "wall_ms": elapsed})
            break
        try:
            output = json.loads(proc.stdout)
            runs.append({
                "verified": output.get("status") == "VERIFIED",
                "wall_ms": elapsed,
                "evidence_sha256": output.get("evidence_sha256"),
                "mode_executed": output.get("mode_executed")
            })
        except json.JSONDecodeError:
            runs.append({"verified": False, "reason": "invalid_json", "wall_ms": elapsed})
            break
    successful = [r["wall_ms"] for r in runs if r["verified"]]
    return {
        "mode": mode,
        "rounds_completed": len(runs),
        "verified_rounds": len(successful),
        "median_wall_ms": round(statistics.median(successful), 2) if successful else None,
        "runs": runs,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--recipe", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--allow-origin", required=True)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if not 1 <= args.rounds <= 10:
        parser.error("rounds must be in 1-10")
    engine = Path(__file__).with_name("request_engine.py")
    results = [measure(engine, mode, args.recipe, args.input, args.allow_origin,
                       args.rounds) for mode in ("browser", "api", "hybrid")]
    hashes = {
        run["evidence_sha256"]
        for item in results for run in item["runs"]
        if run["verified"] and run.get("evidence_sha256")
    }
    parity = len(hashes) == 1 and all(
        item["verified_rounds"] == args.rounds for item in results
    )
    report = {
        "benchmark": "browser-vs-http-vs-hybrid",
        "origin": args.allow_origin,
        "recipe": str(args.recipe),
        "rounds": args.rounds,
        "equal_verified_results": parity,
        "verified_result_hashes": sorted(hashes),
        "model_calls_inside_plugin": 0,
        "metrics": ["subprocess_wall_ms", "verified_output_hash"],
        "not_measured": ["total_browser_process_tree_cpu", "total_browser_process_tree_ram"],
        "note": "Synthetic local fixture is a smoke benchmark, not evidence of production speedup. Browser mode requires installed Playwright and Chromium.",
        "results": results,
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report))
    return 0 if parity else 1


if __name__ == "__main__":
    raise SystemExit(main())
