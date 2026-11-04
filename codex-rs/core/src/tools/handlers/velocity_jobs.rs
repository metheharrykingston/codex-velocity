//! Codex-native bridge to the bundled, zero-model-token job watcher.
//!
//! This is deliberately NOT a generic process launcher. New commands must go
//! through Codex's existing sandboxed, approval-aware exec tool. This handler
//! can attach a monitor to a user-owned PID and inspect/stop a watcher.
//! The watcher itself runs without inference and survives TUI exit.
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use codex_protocol::models::ResponseInputItem;
use codex_tools::{JsonSchema, ResponsesApiTool, ToolName, ToolSpec};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::function_tool::FunctionCallError;
use crate::tools::context::{
    FunctionToolOutput, ToolInvocation, ToolOutput, ToolPayload, boxed_tool_output,
};
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::{CoreToolRuntime, ToolExecutor};

const SCRIPT: &str =
    include_str!("../../../../../task-plugins/status-checker/status_checker.py");
const SCRIPT_FILENAME: &str = "status_checker_v1_20261104.py";
const MAX_TOOL_BYTES: usize = 128 * 1024;
const MAX_JOBS: usize = 25;
const MAX_WAIT: Duration = Duration::from_secs(12);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JobArgs {
    action: String,
    #[serde(default)]
    job_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    lines: Option<u32>,
}

/// No arbitrary shell commands, file paths, environment overrides, or
/// process termination are accepted in native-tool arguments.
fn arguments_for_job(args: &JobArgs) -> Result<Vec<String>, String> {
    let mut argv = Vec::new();
    match args.action.as_str() {
        "watch" => {
            let pid = args.pid.ok_or("watch requires pid")?;
            if pid < 2 {
                return Err("watch pid must be >= 2".into());
            }
            let name = args.name.as_deref().ok_or("watch requires name")?.trim();
            if name.is_empty() || name.len() > 100 || name.chars().any(char::is_control) {
                return Err("watch name must contain 1-100 characters without control line breaks".into());
            }
            argv.extend([
                "attach".to_string(), "--name".to_string(), name.to_string(),
                "--pid".to_string(), pid.to_string(),
            ]);
        }
        "status" | "stop" => {
            let job_id = args.job_id.as_deref().ok_or("action requires job_id")?;
            validate_job_id(job_id)?;
            argv.extend([args.action.clone(), job_id.to_string()]);
        }
        "logs" => {
            let job_id = args.job_id.as_deref().ok_or("logs requires job_id")?;
            validate_job_id(job_id)?;
            let source = args.source.as_deref().unwrap_or("events");
            if !matches!(source, "events" | "stdout" | "stderr" | "monitor") {
                return Err("source must be events, stdout, stderr, or monitor".into());
            }
            let lines = args.lines.unwrap_or(15).clamp(1, 40);
            argv.extend([
                "logs".to_string(), job_id.to_string(), "--source".to_string(),
                source.to_string(), "--lines".to_string(), lines.to_string(),
            ]);
        }
        "list" => argv.push("list".to_string()),
        _ => return Err("invalid action: use watch, status, list, logs, or stop".into()),
    }
    Ok(argv)
}

fn validate_job_id(job_id: &str) -> Result<(), String> {
    if job_id.len() == 36
        && job_id.starts_with("job_")
        && job_id[4..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        Ok(())
    } else {
        Err("job_id must have the form job_<32 hex characters>".to_string())
    }
}

/// Bundle immutable, compile-time-reviewed plugin code into the Codex binary.
/// Do not execute a Python file from the model-editable working directory.
fn prepare_builtin_script(home: &Path) -> Result<PathBuf, String> {
    let dir = home.join("velocity-runtime");
    if dir.is_symlink() {
        return Err("velocity-runtime directory cannot be a symlink".into());
    }
    fs::create_dir_all(&dir).map_err(|err| format!("cannot create watcher runtime: {err}"))?;
    if dir.is_symlink() {
        return Err("velocity-runtime directory cannot be a symlink".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .map_err(|err| format!("cannot restrict watcher runtime: {err}"))?;
    }

    let target = dir.join(SCRIPT_FILENAME);
    match OpenOptions::new().write(true).create_new(true).open(&target) {
        Ok(mut file) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(0o600))
                    .map_err(|err| format!("cannot restrict watcher script: {err}"))?;
            }
            file.write_all(SCRIPT.as_bytes())
                .map_err(|err| format!("cannot write watcher script: {err}"))?;
            file.sync_all()
                .map_err(|err| format!("cannot flush watcher script: {err}"))?;
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(format!("cannot materialize bundled watcher: {error}")),
    }
    let kind = fs::symlink_metadata(&target)
        .map_err(|err| format!("cannot inspect watcher script: {err}"))?
        .file_type();
    if !kind.is_file() {
        return Err("watcher script must be a regular file, never a symlink".into());
    }
    if fs::read(&target).map_err(|err| format!("cannot verify watcher script: {err}"))?
        != SCRIPT.as_bytes()
    {
        return Err("bundled watcher script was modified; refusing to execute it".into());
    }
    Ok(target)
}

struct VelocityJobsOutput(Value);

impl ToolOutput for VelocityJobsOutput {
    fn log_output(&self) -> String {
        self.0.to_string()
    }

    fn success_for_logging(&self) -> bool {
        self.0.get("ok").and_then(Value::as_bool) == Some(true)
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        FunctionToolOutput::from_text(self.0.to_string(), Some(self.success_for_logging()))
            .to_response_item(call_id, payload)
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> Value {
        self.0.clone()
    }
}

pub struct VelocityJobsHandler;

impl VelocityJobsHandler {
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn ToolOutput>, FunctionCallError> {
        let ToolPayload::Function { arguments } = &invocation.payload else {
            return Err(FunctionCallError::RespondToModel(
                "velocity_jobs requires function arguments".to_string(),
            ));
        };
        let args: JobArgs = parse_arguments(arguments)?;
        let argv = arguments_for_job(&args)
            .map_err(FunctionCallError::RespondToModel)?;
        let codex_home = invocation.turn.config.codex_home.to_path_buf();
        let script = prepare_builtin_script(&codex_home)
            .map_err(FunctionCallError::RespondToModel)?;

        let mut command = Command::new("python3");
        command.arg(script).args(&argv).env("CODEX_HOME", codex_home);
        command.kill_on_drop(true);
        let result = tokio::time::timeout(MAX_WAIT, command.output()).await
            .map_err(|_| FunctionCallError::RespondToModel(
                "watcher command timed out; inspect local persisted job state".into()
            ))?
            .map_err(|err| FunctionCallError::RespondToModel(
                format!("failed to invoke bundled status checker: {err}")
            ))?;

        if !result.status.success() {
            let message = String::from_utf8_lossy(&result.stderr);
            return Err(FunctionCallError::RespondToModel(format!(
                "watcher command failed: {}",
                message.chars().take(300).collect::<String>()
            )));
        }
        if result.stdout.len() > MAX_TOOL_BYTES {
            return Err(FunctionCallError::RespondToModel(
                "watcher returned too many results; query a specific job_id".into()
            ));
        }
        let mut data: Value = serde_json::from_slice(&result.stdout)
            .map_err(|err| FunctionCallError::RespondToModel(
                format!("watcher returned invalid JSON: {err}")
            ))?;
        if args.action == "list" {
            let entries = data.as_array_mut().ok_or_else(|| {
                FunctionCallError::RespondToModel("invalid job list response".into())
            })?;
            let total = entries.len();
            let recent = entries.split_off(total.saturating_sub(MAX_JOBS));
            let launcher = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../scripts/velocity-job-status.sh")
                .canonicalize()
                .ok()
                .map(|path| path.to_string_lossy().into_owned());
            data = json!({"jobs": recent, "total_jobs": total,
                "truncated": total > MAX_JOBS,
                "bundled_launcher": launcher,
                "launch_policy": "Use normal approval-controlled exec_command to start jobs with the bundled launcher; this tool cannot run commands."});
        }
        Ok(boxed_tool_output(VelocityJobsOutput(json!({
            "ok": true,
            "action": args.action,
            "scope": "local_codex_host",
            "data": data
        }))))
    }
}

impl ToolExecutor<ToolInvocation> for VelocityJobsHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("velocity_jobs")
    }

    fn spec(&self) -> ToolSpec {
        let properties = BTreeMap::from([
            (
                "action".to_string(),
                JsonSchema::string_enum(
                    ["watch", "status", "list", "logs", "stop"]
                        .into_iter().map(|s| json!(s)).collect(),
                    Some("Operation to perform on a persistent local watcher".to_string()),
                ),
            ),
            (
                "job_id".to_string(),
                JsonSchema::string(Some(
                    "Required for status, logs and stop; returned by watch or bundled launcher".into()
                )),
            ),
            (
                "pid".to_string(),
                JsonSchema::number(Some(
                    "Existing local process ID to watch; never launches a new command".into()
                )),
            ),
            (
                "name".to_string(),
                JsonSchema::string(Some(
                    "Human-readable name for watch; max 100 chars".into()
                )),
            ),
            (
                "source".to_string(),
                JsonSchema::string_enum(
                    ["events", "stdout", "stderr", "monitor"]
                        .into_iter().map(|s| json!(s)).collect(),
                    Some("Bounded log source for logs".into()),
                ),
            ),
            (
                "lines".to_string(),
                JsonSchema::number(Some("Log lines (1-40)".into())),
            ),
        ]);
        ToolSpec::Function(ResponsesApiTool {
            name: "velocity_jobs".to_string(),
            description: "Manage Codex Velocity's bundled persistent job watcher on the LOCAL Codex host: watch an existing owned process PID, list jobs, read actual OS status, fetch short logs, or stop just its monitor. Watcher runs without model calls until explicitly stopped; successful process exit is NOT proof of business outcome. To START a new command, use Codex's normal sandbox/approval-controlled exec_command with scripts/velocity-job-status.sh start; this tool deliberately cannot launch arbitrary commands or kill their underlying processes. Do not stop a watcher unless requested.".into(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(properties, Some(vec!["action".to_string()]), Some(false.into())),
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

impl CoreToolRuntime for VelocityJobsHandler {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(action: &str, pid: Option<u32>, job_id: Option<&str>) -> Result<Vec<String>, String> {
        arguments_for_job(&JobArgs {
            action: action.to_string(), job_id: job_id.map(str::to_string),
            pid, name: Some("test".to_string()), source: None, lines: None,
        })
    }

    #[test]
    fn watch_only_existing_processes() {
        assert!(parse("watch", Some(2), None).is_ok());
        assert!(parse("watch", Some(1), None).is_err());
        assert!(parse("run", None, None).is_err());
        assert!(parse("kill", None, None).is_err());
    }

    #[test]
    fn rejects_non_job_ids() {
        assert!(parse("status", None, Some("../../../etc/passwd")).is_err());
        assert!(parse("stop", None, Some("job_" )).is_err());
        assert!(parse("status", None,
            Some("job_0123456789abcdef0123456789abcdef")).is_ok());
    }

    #[test]
    fn logs_are_bounded() {
        let args = JobArgs {
            action: "logs".to_string(),
            job_id: Some("job_0123456789abcdef0123456789abcdef".into()),
            name: None, pid: None,
            source: Some("events".to_string()), lines: Some(999),
        };
        let argv = arguments_for_job(&args).unwrap();
        assert!(argv.ends_with(&["--lines".to_string(), "40".to_string()]));
    }
}
