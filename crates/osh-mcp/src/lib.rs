use std::{path::PathBuf, sync::Arc};

use osh_engine::{CancelState, SessionManager, SessionManagerError};
use osh_protocol::{
    ExecutionRequest, PrimitiveInvocation, ProcessController, ProcessHandle, ProcessOperation,
    RequestId, SessionId, SessionOperation, StructuredOperation,
};
use osh_runtime::ProcessRegistry;
use rmcp::{
    RoleServer, ServerHandler, ServiceExt,
    handler::server::{
        common::RequestId as McpRequestId,
        router::tool::ToolRouter,
        wrapper::{Json, Parameters},
    },
    model::CancelledNotificationParam,
    schemars::JsonSchema,
    service::NotificationContext,
    tool, tool_handler, tool_router,
    transport::stdio,
};
use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;

type ToolResponse = Result<Json<Value>, Json<Value>>;

#[derive(Debug, Error)]
pub enum McpError {
    #[error("MCP service failed: {0}")]
    Service(String),
    #[error("failed to serialize MCP response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("failed to close MCP session: {0}")]
    Session(#[from] SessionManagerError),
}

#[derive(Clone)]
pub struct OshMcpServer {
    manager: SessionManager,
    session_id: SessionId,
    registry: Arc<ProcessRegistry>,
    tool_router: ToolRouter<Self>,
}

impl OshMcpServer {
    #[must_use]
    pub fn new(
        manager: SessionManager,
        session_id: SessionId,
        registry: Arc<ProcessRegistry>,
    ) -> Self {
        let tool_router = Self::tool_router();
        Self {
            manager,
            session_id,
            registry,
            tool_router,
        }
    }

    async fn run_operation(&self, operation: StructuredOperation) -> ToolResponse {
        let request = ExecutionRequest::structured(operation);
        self.run_request(request).await
    }

    async fn run_request(&self, request: ExecutionRequest) -> ToolResponse {
        match self.manager.execute(&self.session_id, request).await {
            Ok(result) => result_response(result),
            Err(error) => Err(tool_failure("session_error", error.to_string())),
        }
    }

    async fn process_operation(&self, operation: ProcessOperation) -> ToolResponse {
        match operation {
            ProcessOperation::ProcessList => {
                tool_value(json!({"processes": self.registry.list(&self.session_id)}))
            }
            ProcessOperation::ProcessInspect { handle } => {
                match self.registry.inspect(&self.session_id, &handle) {
                    Some(process) => tool_value(json!({"process": process})),
                    None => Err(not_found(&handle)),
                }
            }
            ProcessOperation::ProcessKill { handle, force } => {
                match self.registry.kill(&self.session_id, &handle, force).await {
                    Ok(result) => tool_value(json!({"kill": result})),
                    Err(error) => Err(tool_failure(&error.code, error.message)),
                }
            }
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsReadInput {
    path: PathBuf,
    start_line: Option<usize>,
    end_line: Option<usize>,
    max_lines: Option<usize>,
    max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct CodeSearchInput {
    pattern: String,
    path: Option<PathBuf>,
    glob: Option<String>,
    context_lines: Option<usize>,
    max_results: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PatchEditInput {
    old_text: String,
    new_text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsPatchInput {
    path: PathBuf,
    expected_sha256: Option<String>,
    #[serde(default)]
    edits: Vec<PatchEditInput>,
    unified_diff: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsWriteInput {
    path: PathBuf,
    content: String,
    expected_sha256: Option<String>,
    #[serde(default)]
    create_only: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsDeleteInput {
    path: PathBuf,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsMkdirInput {
    path: PathBuf,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsMoveInput {
    source: PathBuf,
    destination: PathBuf,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsCopyInput {
    source: PathBuf,
    destination: PathBuf,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsStatInput {
    path: PathBuf,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct FsListInput {
    path: Option<PathBuf>,
    #[serde(default)]
    recursive: bool,
    #[serde(default)]
    include_hidden: bool,
    max_entries: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct OutputReadInput {
    artifact_id: String,
    #[serde(default)]
    offset: u64,
    max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct OutputTailInput {
    artifact_id: String,
    max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ExecuteInput {
    source: String,
    request_id: Option<String>,
    timeout_ms: Option<u64>,
    output_limit_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct PwdInput {}

#[derive(Debug, Deserialize, JsonSchema)]
struct CdInput {
    path: Option<PathBuf>,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ExportInput {
    key: String,
    value: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct UnsetInput {
    key: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct EmptyInput {}

#[derive(Debug, Deserialize, JsonSchema)]
struct CancelInput {
    request_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ProcessInspectInput {
    handle: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
struct ProcessKillInput {
    handle: String,
    #[serde(default)]
    force: bool,
}

#[tool_router]
impl OshMcpServer {
    #[tool(
        name = "osh_fs_read",
        description = "Read UTF-8 file content with line and byte budgets"
    )]
    async fn fs_read(&self, Parameters(input): Parameters<FsReadInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsRead {
                path: input.path,
                start_line: input.start_line,
                end_line: input.end_line,
                max_lines: input.max_lines,
                max_bytes: input.max_bytes,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_code_search",
        description = "Search code with ignore-aware filtering"
    )]
    async fn code_search(&self, Parameters(input): Parameters<CodeSearchInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::CodeSearch {
                pattern: input.pattern,
                path: input.path,
                glob: input.glob,
                context_lines: input.context_lines,
                max_results: input.max_results,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_patch",
        description = "Apply atomic exact-context edits or one standard unified diff to a UTF-8 file"
    )]
    async fn fs_patch(&self, Parameters(input): Parameters<FsPatchInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsPatch {
                path: input.path,
                expected_sha256: input.expected_sha256,
                edits: input
                    .edits
                    .into_iter()
                    .map(|edit| osh_protocol::PatchEdit {
                        old_text: edit.old_text,
                        new_text: edit.new_text,
                    })
                    .collect(),
                unified_diff: input.unified_diff,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_write",
        description = "Create or atomically replace a UTF-8 file, with optional hash and create-only guards"
    )]
    async fn fs_write(&self, Parameters(input): Parameters<FsWriteInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsWrite {
                path: input.path,
                content: input.content,
                expected_sha256: input.expected_sha256,
                create_only: input.create_only,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_delete",
        description = "Delete one regular file; directories require explicit future support"
    )]
    async fn fs_delete(&self, Parameters(input): Parameters<FsDeleteInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsDelete { path: input.path },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_mkdir",
        description = "Create one directory; the parent directory must already exist"
    )]
    async fn fs_mkdir(&self, Parameters(input): Parameters<FsMkdirInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsMkdir { path: input.path },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_move",
        description = "Move one regular file within the workspace; existing destinations require overwrite=true"
    )]
    async fn fs_move(&self, Parameters(input): Parameters<FsMoveInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsMove {
                source: input.source,
                destination: input.destination,
                overwrite: input.overwrite,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_copy",
        description = "Copy one regular file within the workspace; existing destinations require overwrite=true"
    )]
    async fn fs_copy(&self, Parameters(input): Parameters<FsCopyInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsCopy {
                source: input.source,
                destination: input.destination,
                overwrite: input.overwrite,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_stat",
        description = "Inspect one workspace path and return its type, size, readonly status and modification time"
    )]
    async fn fs_stat(&self, Parameters(input): Parameters<FsStatInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsStat { path: input.path },
        ))
        .await
    }

    #[tool(
        name = "osh_fs_list",
        description = "List workspace directory entries deterministically with bounded recursive traversal"
    )]
    async fn fs_list(&self, Parameters(input): Parameters<FsListInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::FsList {
                path: input.path,
                recursive: input.recursive,
                include_hidden: input.include_hidden,
                max_entries: input.max_entries,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_output_read",
        description = "Read a byte range from a full output artifact"
    )]
    async fn output_read(&self, Parameters(input): Parameters<OutputReadInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::OutputRead {
                artifact_id: input.artifact_id,
                offset: input.offset,
                max_bytes: input.max_bytes,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_output_tail",
        description = "Read the tail of a full output artifact"
    )]
    async fn output_tail(&self, Parameters(input): Parameters<OutputTailInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Primitive(
            PrimitiveInvocation::OutputTail {
                artifact_id: input.artifact_id,
                max_bytes: input.max_bytes,
            },
        ))
        .await
    }

    #[tool(
        name = "osh_execute",
        description = "Execute supported POSIX shell source"
    )]
    async fn execute(
        &self,
        Parameters(input): Parameters<ExecuteInput>,
        mcp_request_id: McpRequestId,
    ) -> ToolResponse {
        let mut request = ExecutionRequest::posix(input.source);
        request.request_id = input
            .request_id
            .map(RequestId::new)
            .unwrap_or_else(|| RequestId::new(mcp_request_id.0.to_string()));
        if let Some(timeout_ms) = input.timeout_ms {
            request.timeout_ms = timeout_ms;
        }
        if let Some(output_limit_bytes) = input.output_limit_bytes {
            request.output_limit_bytes = output_limit_bytes;
        }
        self.run_request(request).await
    }

    #[tool(
        name = "osh_session_info",
        description = "Return the current Osh session"
    )]
    async fn session_info(&self, Parameters(_): Parameters<EmptyInput>) -> ToolResponse {
        match self.manager.info(&self.session_id) {
            Some(info) => tool_value(json!({
                "session_id": info.id,
                "cwd": info.cwd,
                "state": format!("{:?}", info.state).to_lowercase()
            })),
            None => Err(tool_failure("unknown_session", "session no longer exists")),
        }
    }

    #[tool(
        name = "osh_pwd",
        description = "Return the current session working directory"
    )]
    async fn pwd(&self, Parameters(_): Parameters<PwdInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::Pwd))
            .await
    }

    #[tool(
        name = "osh_cd",
        description = "Change the current session working directory"
    )]
    async fn cd(&self, Parameters(input): Parameters<CdInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::Cd {
            path: input.path,
        }))
        .await
    }

    #[tool(
        name = "osh_export",
        description = "Set a persistent session environment variable"
    )]
    async fn export(&self, Parameters(input): Parameters<ExportInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::Export {
            key: input.key,
            value: input.value,
        }))
        .await
    }

    #[tool(
        name = "osh_unset",
        description = "Unset a persistent session environment variable"
    )]
    async fn unset(&self, Parameters(input): Parameters<UnsetInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::Unset {
            key: input.key,
        }))
        .await
    }

    #[tool(name = "osh_tx_begin", description = "Begin a native file transaction")]
    async fn tx_begin(&self, Parameters(_): Parameters<EmptyInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::TxBegin))
            .await
    }

    #[tool(
        name = "osh_tx_commit",
        description = "Commit the active native file transaction"
    )]
    async fn tx_commit(&self, Parameters(_): Parameters<EmptyInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::TxCommit))
            .await
    }

    #[tool(
        name = "osh_tx_preview",
        description = "Preview files and text diffs pending in the active native file transaction"
    )]
    async fn tx_preview(&self, Parameters(_): Parameters<EmptyInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::TxPreview {
            max_bytes: None,
        }))
        .await
    }

    #[tool(
        name = "osh_tx_rollback",
        description = "Roll back the active native file transaction"
    )]
    async fn tx_rollback(&self, Parameters(_): Parameters<EmptyInput>) -> ToolResponse {
        self.run_operation(StructuredOperation::Session(SessionOperation::TxRollback))
            .await
    }

    #[tool(
        name = "osh_cancel",
        description = "Cancel a running or queued Osh request"
    )]
    async fn cancel(&self, Parameters(input): Parameters<CancelInput>) -> ToolResponse {
        let state = self
            .manager
            .cancel(&self.session_id, &RequestId::new(input.request_id))
            .await;
        let state = match state {
            CancelState::Accepted => "accepted",
            CancelState::AlreadyFinished => "already_finished",
            CancelState::UnknownRequest => "unknown_request",
        };
        tool_value(json!({"state": state}))
    }

    #[tool(
        name = "osh_process_list",
        description = "List processes owned by this Osh session"
    )]
    async fn process_list(&self, Parameters(_): Parameters<EmptyInput>) -> ToolResponse {
        self.process_operation(ProcessOperation::ProcessList).await
    }

    #[tool(
        name = "osh_process_inspect",
        description = "Inspect an owned Osh process handle"
    )]
    async fn process_inspect(
        &self,
        Parameters(input): Parameters<ProcessInspectInput>,
    ) -> ToolResponse {
        self.process_operation(ProcessOperation::ProcessInspect {
            handle: ProcessHandle::new(input.handle),
        })
        .await
    }

    #[tool(
        name = "osh_process_kill",
        description = "Signal an owned Osh process handle"
    )]
    async fn process_kill(&self, Parameters(input): Parameters<ProcessKillInput>) -> ToolResponse {
        self.process_operation(ProcessOperation::ProcessKill {
            handle: ProcessHandle::new(input.handle),
            force: input.force,
        })
        .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for OshMcpServer {
    async fn on_cancelled(
        &self,
        notification: CancelledNotificationParam,
        _context: NotificationContext<RoleServer>,
    ) {
        if let Some(request_id) = notification.request_id {
            let _ = self
                .manager
                .cancel(&self.session_id, &RequestId::new(request_id.to_string()))
                .await;
        }
    }
}

pub async fn run_stdio(
    manager: SessionManager,
    session_id: SessionId,
    registry: Arc<ProcessRegistry>,
) -> Result<(), McpError> {
    let server = OshMcpServer::new(manager.clone(), session_id.clone(), registry);
    let service = server
        .serve(stdio())
        .await
        .map_err(|error| McpError::Service(error.to_string()))?;
    service
        .waiting()
        .await
        .map_err(|error| McpError::Service(error.to_string()))?;
    manager.close(&session_id).await?;
    Ok(())
}

fn result_response(result: osh_protocol::ExecutionResult) -> ToolResponse {
    let value = serde_json::to_value(result).map_err(|error| {
        Json(json!({
            "ok": false,
            "error": {"code": "serialization_error", "message": error.to_string()}
        }))
    })?;
    if value["ok"] == true {
        Ok(Json(value))
    } else {
        Err(Json(value))
    }
}

fn tool_value(value: Value) -> ToolResponse {
    if value["ok"] == false {
        Err(Json(value))
    } else {
        Ok(Json(value))
    }
}

fn tool_failure(code: &str, message: impl Into<String>) -> Json<Value> {
    Json(json!({
        "ok": false,
        "error": {
            "code": code,
            "message": message.into(),
            "hint": "run `osh doctor` and verify the session and request state"
        }
    }))
}

fn not_found(handle: &ProcessHandle) -> Json<Value> {
    tool_failure(
        "process_not_found",
        format!("process handle `{handle}` is not active in this session"),
    )
}
