//! Independent, read-only business functions. No workflow graph or automatic submission.
//! Input comes only from workspace_batch's sandbox-aware, bounded file reads.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ROWS: usize = 2000;
const MAX_ISSUES: usize = 20;

pub(super) fn catalog() -> Value {
    json!({
        "selection": "independent functions; the model chooses what to call next from each result",
        "read_only": true,
        "functions": [
            {
                "name": "gst_invoice_precheck",
                "input": "UTF-8 CSV path (headers: invoice_number, supplier_gstin or gstin, taxable_value)",
                "purpose": "check duplicate invoice identities, missing fields, decimal amounts and basic GSTIN format",
                "not_a_tax_compliance_verdict": true
            },
            {
                "name": "gst_invoice_reconcile",
                "input": "two UTF-8 CSV paths (path and compare_path)",
                "purpose": "compare invoice identities and taxable values across two files",
                "not_a_tax_compliance_verdict": true
            }
        ],
        "requires_human_approval_for_filing": true
    })
}

fn csv_fields(line: &str) -> Result<Vec<String>, String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                current.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                fields.push(current.trim().to_owned());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    if quoted {
        return Err("multiline or unclosed CSV quoted field is not supported".into());
    }
    fields.push(current.trim().to_owned());
    Ok(fields)
}

fn parse_paise(raw: &str) -> Result<i128, String> {
    let raw = raw.trim();
    let mut parts = raw.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next();
    if major.is_empty() || !major.bytes().all(|c| c.is_ascii_digit())
        || parts.next().is_some() {
        return Err("amount must be a nonnegative decimal with at most two places".into());
    }
    let whole = major.parse::<i128>()
        .map_err(|_| "amount exceeds supported range")?;
    let fraction = match minor {
        None => 0,
        Some("") => return Err("amount has an empty fractional part".into()),
        Some(n) if n.len() <= 2 && n.bytes().all(|c| c.is_ascii_digit()) => {
            n.parse::<i128>().map_err(|_| "invalid fractional amount")?
                * if n.len() == 1 { 10 } else { 1 }
        }
        Some(_) => return Err("amount must have at most two decimal places".into()),
    };
    whole.checked_mul(100).and_then(|v| v.checked_add(fraction))
        .ok_or_else(|| "amount exceeds supported range".to_owned())
}

fn paise_string(v: i128) -> String {
    format!("{}.{:02}", v / 100, v % 100)
}

struct Invoice {
    key: String,
    taxable_paise: i128,
    row: usize,
}
struct Parsed {
    invoices: Vec<Invoice>,
    issues: Vec<Value>,
    issue_count: usize,
    total_paise: i128,
}
fn issue(target: &mut Parsed, row: usize, field: &str, reason: &str) {
    target.issue_count += 1;
    if target.issues.len() < MAX_ISSUES {
        target.issues.push(json!({"row": row, "field": field, "issue": reason}));
    }
}
fn parse_invoices(data: &str) -> Result<Parsed, String> {
    let mut lines = data.lines();
    let head = lines.next().ok_or("CSV is empty")?;
    let headers = csv_fields(head.trim_start_matches('\u{feff}'))?;
    let headers = headers.iter()
        .map(|h| h.to_ascii_lowercase().replace(' ', "_"))
        .collect::<Vec<_>>();
    let column = |names: &[&str]| names.iter()
        .find_map(|name| headers.iter().position(|h| h == name));
    let invoice_col = column(&["invoice_number", "invoice_no", "invoice_id"])
        .ok_or("missing column invoice_number")?;
    let gstin_col = column(&["supplier_gstin", "gstin"])
        .ok_or("missing column supplier_gstin or gstin")?;
    let amount_col = column(&["taxable_value", "taxable_amount"])
        .ok_or("missing column taxable_value")?;
    let mut result = Parsed {
        invoices: Vec::new(), issues: Vec::new(), issue_count: 0, total_paise: 0
    };
    let mut identities = BTreeSet::new();
    for (index, line) in lines.enumerate() {
        if line.trim().is_empty() { continue; }
        let row = index + 2;
        if result.invoices.len() + result.issue_count >= MAX_ROWS {
            return Err(format!("more than {MAX_ROWS} rows/issues; split the file"));
        }
        let fields = csv_fields(line)?;
        if fields.len() != headers.len() {
            issue(&mut result, row, "csv", "row has a different number of columns");
            continue;
        }
        let number = fields[invoice_col].trim();
        let gstin = fields[gstin_col].trim().to_ascii_uppercase();
        if number.is_empty() {
            issue(&mut result, row, "invoice_number", "invoice number missing");
            continue;
        }
        if gstin.len() != 15 || !gstin.bytes().all(|c| c.is_ascii_alphanumeric()) {
            issue(&mut result, row, "supplier_gstin", "GSTIN must be 15 ASCII letters/digits (format only)");
            continue;
        }
        let key = format!("{gstin}::{number}");
        if !identities.insert(key.clone()) {
            issue(&mut result, row, "invoice_number", "duplicate supplier GSTIN + invoice number");
            continue;
        }
        match parse_paise(&fields[amount_col]) {
            Ok(amount) => {
                result.total_paise = result.total_paise.checked_add(amount)
                    .ok_or("taxable sum exceeds supported range")?;
                result.invoices.push(Invoice { key, taxable_paise: amount, row });
            }
            Err(reason) => issue(&mut result, row, "taxable_value", &reason),
        }
    }
    Ok(result)
}
pub(super) fn invoice_precheck(data: &str) -> Result<Value, String> {
    let p = parse_invoices(data)?;
    Ok(json!({
        "function": "gst_invoice_precheck",
        "valid_invoice_count": p.invoices.len(),
        "issue_count": p.issue_count,
        "issues": p.issues,
        "issues_truncated": p.issue_count > MAX_ISSUES,
        "taxable_value_total_inr_valid_rows": paise_string(p.total_paise),
        "ready_for_portal_submission": false,
        "note": "Basic data quality checks only, not GST legal validation or filing"
    }))
}
pub(super) fn invoice_reconcile(books: &str, comparison: &str, example_limit: usize) -> Result<Value, String> {
    let left = parse_invoices(books)?;
    let right = parse_invoices(comparison)?;
    if left.issue_count != 0 || right.issue_count != 0 {
        return Ok(json!({
            "function": "gst_invoice_reconcile", "complete": false,
            "books_issue_count": left.issue_count, "comparison_issue_count": right.issue_count,
            "books_issues": left.issues, "comparison_issues": right.issues,
            "reason": "resolve invoice data issues before reconciliation"
        }));
    }
    let lookup = right.invoices.iter().map(|item| (item.key.as_str(), item))
        .collect::<BTreeMap<_, _>>();
    let mut left_ids = BTreeSet::new();
    let mut mismatches = Vec::new();
    let mut mismatch_count = 0usize;
    let mut matched = 0usize;
    let mut missing_in_comparison = 0usize;
    let mut missing_in_books = 0usize;
    let mut taxable_value_mismatches = 0usize;
    let example_limit = example_limit.min(MAX_ISSUES);
    for invoice in &left.invoices {
        left_ids.insert(invoice.key.as_str());
        match lookup.get(invoice.key.as_str()) {
            None => {
                mismatch_count += 1;
                missing_in_comparison += 1;
                if mismatches.len() < example_limit {
                    mismatches.push(json!({"identity": invoice.key, "books_row": invoice.row,
                        "difference": "missing in comparison"}));
                }
            }
            Some(other) if other.taxable_paise != invoice.taxable_paise => {
                mismatch_count += 1;
                taxable_value_mismatches += 1;
                if mismatches.len() < example_limit {
                    mismatches.push(json!({
                        "identity": invoice.key, "books_row": invoice.row,
                        "comparison_row": other.row,
                        "books_taxable_inr": paise_string(invoice.taxable_paise),
                        "comparison_taxable_inr": paise_string(other.taxable_paise),
                        "difference": "taxable value mismatch"
                    }));
                }
            }
            Some(_) => matched += 1,
        }
    }
    for item in &right.invoices {
        if !left_ids.contains(item.key.as_str()) {
            mismatch_count += 1;
            missing_in_books += 1;
            if mismatches.len() < example_limit {
                mismatches.push(json!({"identity": item.key, "comparison_row": item.row,
                    "difference": "missing in books"}));
            }
        }
    }
    Ok(json!({
        "function": "gst_invoice_reconcile", "complete": true,
        "matched": matched, "mismatch_count": mismatch_count,
        "missing_in_comparison": missing_in_comparison,
        "missing_in_books": missing_in_books,
        "taxable_value_mismatches": taxable_value_mismatches,
        "mismatches": mismatches, "mismatches_truncated": mismatch_count > example_limit,
        "books_taxable_inr": paise_string(left.total_paise),
        "comparison_taxable_inr": paise_string(right.total_paise),
        "ready_for_portal_submission": false
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    const GSTIN: &str = "27ABCDE1234F1Z5";
    #[test]
    fn detects_invalid_and_duplicate_gst_data() {
        let source = format!(
            "invoice_number,supplier_gstin,taxable_value\nA,{GSTIN},100.20\nA,{GSTIN},9.00\nB,BAD,10\n"
        );
        let result = invoice_precheck(&source).unwrap();
        assert_eq!(result["valid_invoice_count"], 1);
        assert_eq!(result["issue_count"], 2);
        assert_eq!(result["taxable_value_total_inr_valid_rows"], "100.20");
    }
    #[test]
    fn reconciles_two_independent_invoice_files() {
        let a = format!(
            "invoice_number,supplier_gstin,taxable_value\nA,{GSTIN},100.00\nB,{GSTIN},45.00\n"
        );
        let b = format!(
            "invoice_number,supplier_gstin,taxable_value\nA,{GSTIN},100.00\nB,{GSTIN},46.00\n"
        );
        let result = invoice_reconcile(&a, &b, 5).unwrap();
        assert_eq!(result["matched"], 1);
        assert_eq!(result["mismatch_count"], 1);
        assert_eq!(result["taxable_value_mismatches"], 1);
        assert_eq!(result["missing_in_comparison"], 0);
        assert_eq!(result["missing_in_books"], 0);
    }
    #[test]
    fn limits_returned_mismatch_samples_without_losing_counts() {
        let a = format!(
            "invoice_number,supplier_gstin,taxable_value\nA,{GSTIN},100.00\nB,{GSTIN},200.00\nC,{GSTIN},300.00\n"
        );
        let b = format!(
            "invoice_number,supplier_gstin,taxable_value\nA,{GSTIN},110.00\nB,{GSTIN},220.00\nD,{GSTIN},400.00\n"
        );
        let result = invoice_reconcile(&a, &b, 1).unwrap();
        assert_eq!(result["mismatch_count"], 4);
        assert_eq!(result["missing_in_comparison"], 1);
        assert_eq!(result["missing_in_books"], 1);
        assert_eq!(result["taxable_value_mismatches"], 2);
        assert_eq!(result["mismatches"].as_array().unwrap().len(), 1);
        assert_eq!(result["mismatches_truncated"], true);
    }
    #[test]
    fn handles_quoted_csv_and_rejects_nondecimal_money() {
        assert_eq!(csv_fields("\"A, 123\",GSTIN,10").unwrap()[0], "A, 123");
        assert!(parse_paise("1.234").is_err());
        assert!(parse_paise("-1").is_err());
        assert_eq!(parse_paise("10.50").unwrap(), 1050);
    }
}
