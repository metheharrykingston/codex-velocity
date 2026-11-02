#!/usr/bin/env python3
"""Synthetic GST invoice reconciliation benchmark for Codex Velocity.

Uses only Python's standard library. Produces two normalized example CSVs;
these are NOT official GSTR-2B exports or a legal GST return.
"""
import argparse
import csv
import json
from decimal import Decimal
from pathlib import Path

GSTIN = "27ABCDE1234F1Z5"  # Deliberately synthetic example, not a real supplier.
MISSING_COMPARISON = {11, 121, 301, 402, 579, 690}
AMOUNT_MISMATCH = {17, 118, 207, 318, 427, 509, 612, 703}
EXTRA_COMPARISON = range(801, 806)
HEADER = ["invoice_number", "supplier_gstin", "taxable_value", "invoice_date", "vendor_name"]


def amount_for(index: int) -> Decimal:
    return Decimal(100 + ((index * 37) % 791)) + Decimal((index * 13) % 100) / 100


def row(index: int, amount: Decimal) -> dict:
    return {
        "invoice_number": f"INV-2026-{index:04d}",
        "supplier_gstin": GSTIN,
        "taxable_value": f"{amount:.2f}",
        "invoice_date": f"2026-10-{(index % 28) + 1:02d}",
        "vendor_name": "Synthetic Demo Supplier",
    }


def write_csv(path: Path, rows: list[dict]) -> None:
    with path.open("w", encoding="utf-8", newline="") as output:
        writer = csv.DictWriter(output, fieldnames=HEADER)
        writer.writeheader()
        writer.writerows(rows)


def generate(destination: Path) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    books = [row(i, amount_for(i)) for i in range(1, 721)]
    comparison = []
    for i in range(1, 721):
        if i in MISSING_COMPARISON:
            continue
        value = amount_for(i)
        if i in AMOUNT_MISMATCH:
            value += Decimal("11.25")
        comparison.append(row(i, value))
    comparison += [row(i, Decimal("150.00")) for i in EXTRA_COMPARISON]

    book_file = destination / "books_purchase_register.csv"
    comparison_file = destination / "gstr2b_normalized_example.csv"
    write_csv(book_file, books)
    write_csv(comparison_file, comparison)

    # Ground truth lives OUTSIDE the test working directory.
    gold_file = destination.parent / f"{destination.name}_expected.json"
    expected = {
        "case": "synthetic_gst_reconciliation_v1",
        "books_invoice_count": len(books),
        "comparison_invoice_count": len(comparison),
        "matched": len(books) - len(MISSING_COMPARISON) - len(AMOUNT_MISMATCH),
        "mismatch_count": len(MISSING_COMPARISON) + len(AMOUNT_MISMATCH) + len(EXTRA_COMPARISON),
        "missing_in_comparison": len(MISSING_COMPARISON),
        "missing_in_books": len(EXTRA_COMPARISON),
        "taxable_value_mismatches": len(AMOUNT_MISMATCH),
        "books_total_inr": f"{sum((amount_for(i) for i in range(1,721)), Decimal('0')):.2f}",
        "comparison_total_inr": f"{sum((Decimal(x['taxable_value']) for x in comparison), Decimal('0')):.2f}",
        "books_file": book_file.name,
        "comparison_file": comparison_file.name,
        "task_completed_condition": "correct data quality reconciliation, not tax portal filing",
    }
    gold_file.write_text(json.dumps(expected, indent=2) + "\n", encoding="utf-8")
    for p in (book_file, comparison_file):
        if p.stat().st_size > 256 * 1024:
            raise ValueError(f"{p.name} exceeds native tool's 256 KiB read cap")
    print(f"Benchmark files: {destination.resolve()}")
    print(f"Ground truth:     {gold_file.resolve()} (outside task cwd)")
    print(json.dumps(expected, indent=2))
    print("\nLaunch Codex with cwd set to the benchmark directory; use fresh threads.")


def read_receipt(path: Path) -> dict:
    doc = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(doc.get("responses"), list):
        raise ValueError(f"{path}: missing per-response ledger; rebuild the latest branch")
    return doc


def report(baseline_file: Path, native_file: Path) -> None:
    a = read_receipt(baseline_file)
    b = read_receipt(native_file)
    if a.get("task_id") == b.get("task_id"):
        raise ValueError("Both receipts have the same task_id; use independent fresh turns")
    a_models = sorted({r.get("model") for r in a["responses"] if r.get("model")})
    b_models = sorted({r.get("model") for r in b["responses"] if r.get("model")})
    if a_models != b_models or not a_models:
        print("WARNING: different/unknown response models; do not compare costs as equivalent.")
        print("Baseline models:", a_models, "Native models:", b_models)
    if a.get("status") != "completed" or b.get("status") != "completed":
        print("WARNING: at least one task failed; savings cannot count as a successful benchmark.")
    ac = a.get("task_ai_cost_nano_usd")
    bc = b.get("task_ai_cost_nano_usd")
    if ac is None or bc is None:
        print("Cost unavailable for at least one task. Inspect per-response model/usage.")
        print("Baseline cost:", ac, "Native cost:", bc)
        return
    ac, bc = int(ac), int(bc)
    print("metric                  baseline         native")
    print("-" * 55)
    for label, key in [
        ("status", "status"),
        ("input tokens", "input_tokens"),
        ("cached input tokens", "cached_input_tokens"),
        ("output tokens", "output_tokens"),
        ("responses", "response_count"),
        ("duration milliseconds", "duration_ms"),
    ]:
        print(f"{label:23} {str(a.get(key, '?')):16} {str(b.get(key, '?')):16}")
    print(f"{'cost in nano-USD':23} {ac:<16} {bc:<16}")
    if ac == 0:
        print("Baseline cost was zero; relative reduction is undefined.")
    else:
        reduction_percent = Decimal((ac - bc) * 100) / Decimal(ac)
        print(f"AI cost reduction: {reduction_percent:.2f}%")
        if reduction_percent > 50:
            print("Reduction target: candidate achieved; verify accuracy + identical models before acceptance")
        else:
            print("Reduction target: NOT MET")
    print("Accuracy gate: NOT AUTOMATICALLY VERIFIED. Compare BOTH answers with")
    print("the separate *_expected.json ground-truth file before accepting any saving.")
    print("Cost is API-rate-equivalent, not necessarily a ChatGPT subscription invoice.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    g = commands.add_parser("generate", help="Create deterministic fake GST benchmark files")
    g.add_argument("--out", type=Path, required=True, help="Directory for Codex task inputs")
    c = commands.add_parser("compare", help="Compare two per-response JSON task receipts")
    c.add_argument("--baseline", type=Path, required=True)
    c.add_argument("--native", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "generate":
        generate(args.out)
    elif args.command == "compare":
        report(args.baseline, args.native)


if __name__ == "__main__":
    main()
