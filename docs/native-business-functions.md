# Native business functions (no workflow)

Codex Velocity now has independent, read-only Rust functions. The model chooses
which functions to call based on the user's request and previous results. There
is no predefined GST workflow and no automatic government submission.

These functions are exposed through workspace_batch with
features.lite_workspace_batch=true.

Operations:
- list_business_functions: discover native business capabilities; path="."
- gst_invoice_precheck: inspect CSV header, invoice identities, GSTIN length and
  character format, duplicate keys, and nonnegative taxable decimal amounts.
- gst_invoice_reconcile: compare two normalized CSV files by GSTIN + invoice
  number and taxable value. Uses path and compare_path.
- Existing list_directory, read_file, search_text and find_files remain available.

Sample input in one workspace_batch call:

    {
      "operations": [
        {"type": "list_business_functions", "path": "."},
        {"type": "gst_invoice_precheck", "path": "invoices.csv"},
        {"type": "gst_invoice_reconcile", "path": "books.csv", "compare_path": "supplier.csv"}
      ]
    }

CSV headers: invoice_number, supplier_gstin (or gstin), taxable_value.
Aliases invoice_no, invoice_id and taxable_amount are accepted.
Single-line quoted values are supported. Multiline quoted values, negative
amounts and precision greater than two decimals are rejected. Invalid or
duplicate invoices block complete reconciliation, rather than disappearing.

These are DATA QUALITY operations, not a tax-law compliance verdict.
They do not validate GSTIN check digits, return filing periods, GST rates,
input tax credit or liabilities. Real GSTR-1/2B formats require normalization
adapters before these operations can be used. No GST portal login, upload,
signing, filing, payment, data mutation or network requests are performed.
Future portal submission requires explicit authorization and human approval.

The sandbox-aware executor limits file access; each file is capped at 256 KiB.
Outputs are bounded. Tool inputs are not included in cost receipts.

Local tests:

    cd ~/Downloads/codex-upstream-38234/codex-rs
    cargo test -p codex-core --lib business_functions -j 2
    cargo test -p codex-core --lib workspace_batch -j 2
