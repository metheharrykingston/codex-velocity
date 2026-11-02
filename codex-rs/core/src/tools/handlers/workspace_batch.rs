//! Bounded read-only workspace batching. Every filesystem operation uses the
//! selected executor's sandbox-aware filesystem rather than std::fs or a shell.
mod business_functions;
use std::collections::BTreeMap;
use std::path::{Component, Path};

use codex_exec_server::{
    ExecutorFileSystem, FileSystemSandboxContext, GetMetadataOptions, ReadFileOptions,
    WalkEntryKind, WalkOptions,
};
use codex_protocol::models::ResponseInputItem;
use codex_tools::{JsonSchema, ResponsesApiTool, ToolName, ToolSpec};
use codex_utils_path_uri::PathUri;
use futures::future::join_all;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::function_tool::FunctionCallError;
use crate::tools::context::{
    FunctionToolOutput, ToolEnvironments, ToolInvocation, ToolOutput, ToolPayload,
    boxed_tool_output,
};
use crate::tools::handlers::{function_tool_environment, parse_arguments, selected_executor};
use crate::tools::registry::{CoreToolRuntime, ToolExecutor};

const MAX_OPERATIONS: usize = 8;
const MAX_FILE_BYTES: u64 = 256 * 1024;
const MAX_LINES: usize = 40;
const MAX_RESULTS: usize = 40;
const MAX_LINE_CHARS: usize = 240;

#[derive(Default)]
pub struct WorkspaceBatchHandler {
    include_environment_id: bool,
}

impl WorkspaceBatchHandler {
    pub(crate) fn new(include_environment_id: bool) -> Self {
        Self {
            include_environment_id,
        }
    }

    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn ToolOutput>, FunctionCallError> {
        let ToolInvocation {
            environments,
            step_context,
            payload,
            cancellation_token,
            ..
        } = invocation;
        let ToolPayload::Function { arguments } = payload else {
            return Err(FunctionCallError::RespondToModel(
                "workspace_batch requires function arguments".to_string(),
            ));
        };
        let args: BatchArgs = parse_arguments(&arguments)?;
        if args.operations.is_empty() || args.operations.len() > MAX_OPERATIONS {
            return Err(FunctionCallError::RespondToModel(format!(
                "workspace_batch requires 1 to {MAX_OPERATIONS} operations"
            )));
        }
        let environment = selected_executor(&environments, &step_context.environments)?;
        let cwd = environment.cwd().clone();
        let sandbox = environment.sandbox_context(/*additional_permissions*/ None);
        let fs = environment.environment.get_filesystem();

        // No shell process, new model turn, or nested tool invocation is needed.
        // Independent read-only operations can run concurrently.
        let results = join_all(
            args.operations
                .iter()
                .enumerate()
                .map(|(index, operation)| {
                    let fs = fs.as_ref();
                    let cwd = &cwd;
                    let sandbox = &sandbox;
                    let cancellation_token = &cancellation_token;
                    async move {
                        let outcome = if cancellation_token.is_cancelled() {
                            Err("operation cancelled".to_string())
                        } else {
                            execute(operation, fs, cwd, sandbox).await
                        };
                        match outcome {
                            Ok(data) => json!({
                                "index": index,
                                "type": operation.kind,
                                "path": operation.path,
                                "ok": true,
                                "data": data
                            }),
                            Err(error) => json!({
                                "index": index,
                                "type": operation.kind,
                                "path": operation.path,
                                "ok": false,
                                "error": error
                            }),
                        }
                    }
                }),
        )
        .await;
        let success = results.iter().all(|r| r["ok"] == true);
        Ok(boxed_tool_output(BatchOutput(json!({
            "success": success,
            "operation_count": results.len(),
            "results": results
        }))))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchArgs {
    operations: Vec<Operation>,
    #[serde(default)]
    environment_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Operation {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    suffix: Option<String>,
    #[serde(default)]
    compare_path: Option<String>,
    #[serde(default)]
    start_line: Option<usize>,
    #[serde(default)]
    max_lines: Option<usize>,
    #[serde(default)]
    max_results: Option<usize>,
}

fn validate_relative_path(raw: &str) -> Result<(), String> {
    let path = Path::new(raw);
    // A lexical cwd bound plus the executor's real sandbox checks.
    if raw.is_empty()
        || raw.len() > 512
        || raw.contains('\\')
        || raw.contains(':')
        || path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(
            "path must be relative to the current working directory without parent traversal"
                .to_string(),
        );
    }
    Ok(())
}

fn resolve_path(cwd: &PathUri, raw: &str) -> Result<PathUri, String> {
    validate_relative_path(raw)?;
    cwd.join(raw).map_err(|err| format!("invalid path: {err}"))
}

fn limit(requested: Option<usize>, default: usize, max: usize) -> usize {
    requested.unwrap_or(default).clamp(1, max)
}

fn shorten(line: &str) -> String {
    let mut chars = line.chars();
    let short: String = chars.by_ref().take(MAX_LINE_CHARS).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

async fn read_limited(
    fs: &dyn ExecutorFileSystem,
    path: &PathUri,
    sandbox: &FileSystemSandboxContext,
) -> Result<String, String> {
    let meta = fs
        .get_metadata(path, GetMetadataOptions::default(), Some(sandbox))
        .await
        .map_err(|err| format!("metadata failed: {err}"))?;
    if !meta.is_file {
        return Err("path is not a regular file".to_string());
    }
    if meta.size > MAX_FILE_BYTES {
        return Err(format!("file exceeds {} byte limit", MAX_FILE_BYTES));
    }
    let bytes = fs
        .read_file(path, ReadFileOptions::default(), Some(sandbox))
        .await
        .map_err(|err| format!("read failed: {err}"))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("file grew beyond the read limit".to_string());
    }
    String::from_utf8(bytes).map_err(|_| "file is not UTF-8 text".to_string())
}

async fn execute(
    operation: &Operation,
    fs: &dyn ExecutorFileSystem,
    cwd: &PathUri,
    sandbox: &FileSystemSandboxContext,
) -> Result<Value, String> {
    let path = resolve_path(cwd, &operation.path)?;
    match operation.kind.as_str() {
        "list_business_functions" => Ok(business_functions::catalog()),
        "gst_invoice_precheck" => {
            let csv = read_limited(fs, &path, sandbox).await?;
            business_functions::invoice_precheck(&csv)
        }
        "gst_invoice_reconcile" => {
            let other = operation.compare_path.as_deref()
                .ok_or("gst_invoice_reconcile requires compare_path")?;
            let other_path = resolve_path(cwd, other)?;
            let books = read_limited(fs, &path, sandbox).await?;
            let compared = read_limited(fs, &other_path, sandbox).await?;
            business_functions::invoice_reconcile(&books, &compared, operation.max_results.unwrap_or(5))
        }
        "list_directory" => {
            let mut entries = fs
                .read_directory(&path, Some(sandbox))
                .await
                .map_err(|err| format!("list failed: {err}"))?;
            entries.sort_by(|a, b| a.file_name.cmp(&b.file_name));
            let count = entries.len();
            let entries = entries
                .into_iter()
                .take(MAX_RESULTS)
                .map(|e| {
                    json!({
                        "name": e.file_name, "is_directory": e.is_directory, "is_file": e.is_file
                    })
                })
                .collect::<Vec<_>>();
            Ok(json!({"entries": entries, "total": count, "truncated": count > MAX_RESULTS}))
        }
        "read_file" => {
            let text = read_limited(fs, &path, sandbox).await?;
            let start = operation.start_line.unwrap_or(1).max(1);
            let max_lines = limit(operation.max_lines, 25, MAX_LINES);
            let total_lines = text.lines().count();
            let lines = text
                .lines()
                .enumerate()
                .skip(start.saturating_sub(1))
                .take(max_lines)
                .map(|(i, line)| {
                    json!({
                        "line": i + 1, "text": shorten(line)
                    })
                })
                .collect::<Vec<_>>();
            let truncated = start.saturating_sub(1).saturating_add(lines.len()) < total_lines;
            Ok(json!({"lines": lines, "total_lines": total_lines, "truncated": truncated}))
        }
        "search_text" => {
            let query = operation
                .query
                .as_deref()
                .ok_or("search_text requires query")?;
            if query.is_empty() || query.len() > 128 {
                return Err("query must contain 1 to 128 bytes".to_string());
            }
            let text = read_limited(fs, &path, sandbox).await?;
            let max_results = limit(operation.max_results, 20, MAX_RESULTS);
            let mut matches = Vec::new();
            let mut total = 0usize;
            for (index, line) in text.lines().enumerate() {
                if line.contains(query) {
                    total += 1;
                    if matches.len() < max_results {
                        matches.push(json!({"line": index + 1, "text": shorten(line)}));
                    }
                }
            }
            Ok(json!({"matches": matches, "total": total, "truncated": total > max_results}))
        }
        "find_files" => {
            let suffix = operation.suffix.as_deref().unwrap_or("");
            if suffix.len() > 64 || suffix.contains('/') || suffix.contains('\\') {
                return Err("suffix must be at most 64 bytes and contain no separators".to_string());
            }
            let outcome = fs
                .walk(
                    &path,
                    WalkOptions {
                        max_depth: 5,
                        max_directories: 80,
                        max_entries: 800,
                        follow_directory_symlinks: false,
                        prune_hidden_directories: true,
                    },
                    Some(sandbox),
                )
                .await
                .map_err(|err| format!("walk failed: {err}"))?;
            let max_results = limit(operation.max_results, 30, MAX_RESULTS);
            let mut files = outcome
                .entries
                .into_iter()
                .filter(|entry| entry.kind == WalkEntryKind::File)
                .map(|entry| entry.path.to_string())
                .filter(|name| name.ends_with(suffix))
                .collect::<Vec<_>>();
            files.sort();
            let total = files.len();
            files.truncate(max_results);
            Ok(json!({
                "files": files,
                "total_found": total,
                "truncated": outcome.truncated || total > max_results,
                "walk_errors": outcome.errors.len()
            }))
        }
        _ => Err("unknown operation type".to_string()),
    }
}

struct BatchOutput(Value);

impl ToolOutput for BatchOutput {
    fn log_output(&self) -> String {
        self.0.to_string()
    }

    fn success_for_logging(&self) -> bool {
        self.0["success"] == true
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        FunctionToolOutput::from_text(self.0.to_string(), Some(self.success_for_logging()))
            .to_response_item(call_id, payload)
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> Value {
        self.0.clone()
    }
}

impl ToolExecutor<ToolInvocation> for WorkspaceBatchHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("workspace_batch")
    }

    fn spec(&self) -> ToolSpec {
        let mut op_properties = BTreeMap::from([
            (
                "type".to_string(),
                JsonSchema::string_enum(
                    vec![
                        json!("list_directory"),
                        json!("read_file"),
                        json!("search_text"),
                        json!("find_files"),
                        json!("list_business_functions"),
                        json!("gst_invoice_precheck"),
                        json!("gst_invoice_reconcile"),
                    ],
                    Some("Read-only native operation".to_string()),
                ),
            ),
            (
                "path".to_string(),
                JsonSchema::string(Some(
                    "Relative path beneath the turn working directory; use . for the root"
                        .to_string(),
                )),
            ),
            (
                "query".to_string(),
                JsonSchema::string(Some(
                    "Substring for search_text (case-sensitive)".to_string(),
                )),
            ),
            (
                "suffix".to_string(),
                JsonSchema::string(Some(
                    "Optional filename suffix for find_files, such as .rs".to_string(),
                )),
            ),
            (
                "compare_path".to_string(),
                JsonSchema::string(Some(
                    "Second relative, sandboxed CSV file for gst_invoice_reconcile".to_string(),
                )),
            ),
            (
                "start_line".to_string(),
                JsonSchema::number(Some("Starting line (1-based) for read_file".to_string())),
            ),
            (
                "max_lines".to_string(),
                JsonSchema::number(Some("Maximum read lines, capped at 40".to_string())),
            ),
            (
                "max_results".to_string(),
                JsonSchema::number(Some(
                    "Maximum search/find results (40) or GST reconciliation examples (20); GST defaults to 5".to_string(),
                )),
            ),
        ]);
        let op = JsonSchema::object(
            std::mem::take(&mut op_properties),
            Some(vec!["type".to_string(), "path".to_string()]),
            Some(false.into()),
        );
        let mut properties = BTreeMap::from([(
            "operations".to_string(),
            JsonSchema::array(
                op,
                Some("1-8 independent read-only operations, executed concurrently".to_string()),
            ),
        )]);
        if self.include_environment_id {
            properties.insert(
                "environment_id".to_string(),
                JsonSchema::string(Some(
                    "Select a turn environment; omit for primary".to_string(),
                )),
            );
        }
        ToolSpec::Function(ResponsesApiTool {
            name: "workspace_batch".to_string(),
            description: "Independent, read-only native functions. File inspection: list_directory, read_file, search_text, find_files. GST document functions: list_business_functions, gst_invoice_precheck, gst_invoice_reconcile. Choose functions dynamically based on task and results; no fixed workflow. Sandboxed reads; no filing or writes.".to_string(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(properties, Some(vec!["operations".to_string()]), Some(false.into())),
            output_schema: None,
        })
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn handle<'a>(&'a self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'a>
    where
        ToolInvocation: 'a,
    {
        Box::pin(self.handle_call(invocation))
    }
}

impl CoreToolRuntime for WorkspaceBatchHandler {
    fn environments_for_input(
        &self,
        invocation: &ToolInvocation,
    ) -> Result<ToolEnvironments, FunctionCallError> {
        let ToolPayload::Function { arguments } = &invocation.payload else {
            return Err(FunctionCallError::RespondToModel(
                "workspace_batch requires function arguments".to_string(),
            ));
        };
        let args: BatchArgs = parse_arguments(arguments)?;
        function_tool_environment(invocation, |_: BatchArgs| args.environment_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denies_parent_and_absolute_paths() {
        assert!(validate_relative_path("../secrets").is_err());
        assert!(validate_relative_path("/etc/passwd").is_err());
        assert!(validate_relative_path("a\\b").is_err());
        assert!(validate_relative_path("").is_err());
        assert!(validate_relative_path("src/main.rs").is_ok());
        assert!(validate_relative_path(".").is_ok());
    }

    #[test]
    fn output_limits_are_bounded() {
        assert_eq!(limit(Some(500), 20, 40), 40);
        assert_eq!(limit(Some(0), 20, 40), 1);
        assert_eq!(
            shorten(&"x".repeat(500)).chars().count(),
            MAX_LINE_CHARS + 1
        );
    }
}
