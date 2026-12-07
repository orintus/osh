use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use osh_engine::{
    CancelState, Engine, SessionEvent, SessionEventObserver, SessionManager, SessionManagerError,
};
use osh_primitives::NativePrimitiveRunner;
use osh_protocol::{
    CancelDisposition, CancelResult, EventKind, ExecuteParams, ExecutionFailure, ExecutionResult,
    OutputCapture, PROTOCOL_VERSION, ProcessControlError, ProcessController, ProcessInfo,
    ProcessOperation, RequestId, RequestInput, ServeMethod, ServeRequest, ServeResponse,
    SessionCloseParams, SessionCreateParams, SessionId, SessionPolicy, StructuredOperation,
};
use osh_runtime::{NativeProcessRunner, ProcessRegistry, ProcessRegistryEvent};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter},
    task::JoinSet,
};

use crate::error::CliError;

pub async fn serve_stdio(
    cwd: &Path,
    policy: SessionPolicy,
    max_concurrent_requests: usize,
) -> Result<(), CliError> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();
    let (responses, mut response_rx) = tokio::sync::mpsc::channel::<ServeResponse>(256);
    let events = Arc::new(ConnectionEvents::new(responses.clone()));
    let process_events = events.clone();
    let registry = Arc::new(ProcessRegistry::with_observer(Arc::new(
        move |event: ProcessRegistryEvent| match event {
            ProcessRegistryEvent::Started(process) => {
                process_events.emit_process(EventKind::ProcessStarted, process);
            }
            ProcessRegistryEvent::Exited(process) => {
                process_events.emit_process(EventKind::ProcessExited, process);
            }
        },
    )));
    let engine = Engine::new(Arc::new(NativeProcessRunner::with_registry(
        registry.clone(),
    )))
    .with_primitives(Arc::new(NativePrimitiveRunner));
    let manager =
        SessionManager::with_observer(engine, max_concurrent_requests, Some(events.clone()));

    let writer = tokio::spawn(async move {
        let mut output = BufWriter::new(stdout);
        while let Some(response) = response_rx.recv().await {
            let encoded = serde_json::to_vec(&response)?;
            output.write_all(&encoded).await.map_err(CliError::Output)?;
            output.write_all(b"\n").await.map_err(CliError::Output)?;
            output.flush().await.map_err(CliError::Output)?;
        }
        Ok::<(), CliError>(())
    });
    let mut tasks = JoinSet::new();

    while let Some(line) = lines.next_line().await.map_err(CliError::Input)? {
        if line.trim().is_empty() {
            continue;
        }
        let request = match parse_request(&line) {
            Ok(request) => request,
            Err((id, error)) => {
                let _ = responses.send(ServeResponse::error(id, error)).await;
                continue;
            }
        };

        match request {
            ServeRequest::Request {
                protocol_version: _,
                id,
                method,
                params,
            } => match method {
                ServeMethod::SessionCreate => {
                    let params = match serde_json::from_value::<SessionCreateParams>(params) {
                        Ok(params) => params,
                        Err(error) => {
                            let _ = responses
                                .send(invalid_params(id, "session.create", error))
                                .await;
                            continue;
                        }
                    };
                    let session_cwd = params.cwd.unwrap_or_else(|| cwd.to_path_buf());
                    match manager.create(session_cwd, policy.clone()).await {
                        Ok(session_id) => {
                            let result = manager
                                .info(&session_id)
                                .map(|info| {
                                    json!({
                                        "session_id": info.id,
                                        "cwd": info.cwd,
                                        "state": lifecycle_name(info.state)
                                    })
                                })
                                .unwrap_or(Value::Null);
                            let _ = responses.send(ServeResponse::result(id, result)).await;
                        }
                        Err(error) => {
                            let _ = responses.send(session_error(id, error)).await;
                        }
                    }
                }
                ServeMethod::SessionList => {
                    let sessions = manager
                        .list()
                        .into_iter()
                        .map(|session| {
                            json!({
                                "session_id": session.id,
                                "cwd": session.cwd,
                                "state": lifecycle_name(session.state)
                            })
                        })
                        .collect::<Vec<_>>();
                    let _ = responses
                        .send(ServeResponse::result(id, json!({"sessions": sessions})))
                        .await;
                }
                ServeMethod::SessionClose => {
                    let params = match serde_json::from_value::<SessionCloseParams>(params) {
                        Ok(params) => params,
                        Err(error) => {
                            let _ = responses
                                .send(invalid_params(id, "session.close", error))
                                .await;
                            continue;
                        }
                    };
                    match manager.close(&params.session_id).await {
                        Ok(()) => {
                            let _ = responses
                                .send(ServeResponse::result(
                                    id,
                                    json!({"session_id": params.session_id, "closed": true}),
                                ))
                                .await;
                        }
                        Err(error) => {
                            let _ = responses.send(session_error(id, error)).await;
                        }
                    }
                }
                ServeMethod::Execute => {
                    let mut params = match serde_json::from_value::<ExecuteParams>(params) {
                        Ok(params) => params,
                        Err(error) => {
                            let _ = responses.send(invalid_params(id, "execute", error)).await;
                            continue;
                        }
                    };
                    params.request.request_id = id.clone();
                    if let RequestInput::Structured {
                        operation: StructuredOperation::Process(operation),
                    } = params.request.input
                    {
                        events.emit(
                            EventKind::ExecutionAccepted,
                            Some(params.session_id.clone()),
                            Some(id.clone()),
                            Value::Null,
                        );
                        let registry = registry.clone();
                        let manager = manager.clone();
                        let events = events.clone();
                        let responses = responses.clone();
                        tasks.spawn(async move {
                            let result = process_control_response(
                                registry,
                                manager,
                                params.session_id,
                                id.clone(),
                                operation,
                            )
                            .await;
                            events.emit(
                                EventKind::ExecutionFinished,
                                result.session_id.clone(),
                                result.request_id.clone(),
                                json!({"ok": result.ok, "exit_code": result.exit_code}),
                            );
                            let _ = responses
                                .send(ServeResponse::result(
                                    id,
                                    serde_json::to_value(result).unwrap_or(Value::Null),
                                ))
                                .await;
                        });
                    } else {
                        let manager = manager.clone();
                        let responses = responses.clone();
                        let completion =
                            match manager.submit(&params.session_id, params.request).await {
                                Ok(completion) => completion,
                                Err(error) => {
                                    let _ = responses.send(session_error(id, error)).await;
                                    continue;
                                }
                            };
                        tasks.spawn(async move {
                            let response = match completion.await {
                                Ok(Ok(result)) => ServeResponse::result(
                                    id,
                                    serde_json::to_value(result).unwrap_or(Value::Null),
                                ),
                                Ok(Err(error)) => session_error(id, error),
                                Err(_) => session_error(id, SessionManagerError::WorkerStopped),
                            };
                            let _ = responses.send(response).await;
                        });
                    }
                }
            },
            ServeRequest::Cancel {
                protocol_version: _,
                id,
                session_id,
                request_id,
            } => {
                let state = manager.cancel(&session_id, &request_id).await;
                let result = CancelResult {
                    state: match state {
                        CancelState::Accepted => CancelDisposition::Accepted,
                        CancelState::AlreadyFinished => CancelDisposition::AlreadyFinished,
                        CancelState::UnknownRequest => CancelDisposition::UnknownRequest,
                    },
                };
                let _ = responses
                    .send(ServeResponse::result(id, json!(result)))
                    .await;
            }
        }
    }

    while tasks.join_next().await.is_some() {}
    manager.close_all().await;
    drop(manager);
    drop(events);
    drop(registry);
    drop(responses);
    writer
        .await
        .map_err(|error| CliError::Output(std::io::Error::other(error.to_string())))??;
    Ok(())
}

fn parse_request(line: &str) -> Result<ServeRequest, (Option<RequestId>, ExecutionFailure)> {
    let value: Value = serde_json::from_str(line).map_err(|error| {
        let failure = ExecutionFailure::new("invalid_request", error.to_string())
            .with_hint("send one v2 JSON frame per line");
        (None, failure)
    })?;
    let id = value.get("id").and_then(Value::as_str).map(RequestId::new);
    let version = value
        .get("protocol_version")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if version != u64::from(PROTOCOL_VERSION) {
        return Err((
            id,
            ExecutionFailure::new(
                "unsupported_protocol_version",
                format!("server requires protocol v{PROTOCOL_VERSION}, received `{version}`"),
            )
            .with_hint("upgrade the client to protocol v2; v1 remains available in Osh alpha.1"),
        ));
    }
    if value.get("type").is_none() {
        return Err((
            id,
            ExecutionFailure::new("invalid_request", "frame is missing `type`")
                .with_hint("include `type` as `request` or `cancel`"),
        ));
    }
    if value.get("type").and_then(Value::as_str) == Some("request") && value.get("method").is_none()
    {
        return Err((
            id,
            ExecutionFailure::new("invalid_request", "request frame is missing `method`")
                .with_hint("include one of the supported v2 methods in `method`"),
        ));
    }
    serde_json::from_value(value).map_err(|error| {
        (
            id,
            ExecutionFailure::new("invalid_request", error.to_string())
                .with_hint("check the v2 frame schema and method parameters"),
        )
    })
}

fn invalid_params(id: RequestId, method: &str, error: serde_json::Error) -> ServeResponse {
    ServeResponse::error(
        Some(id),
        ExecutionFailure::new("invalid_params", error.to_string())
            .with_hint(format!("check parameters for `{method}`")),
    )
}

fn session_error(id: RequestId, error: SessionManagerError) -> ServeResponse {
    ServeResponse::error(
        Some(id),
        ExecutionFailure::new("session_error", error.to_string())
            .with_hint("refresh `session.list` or create a new session"),
    )
}

const fn lifecycle_name(state: osh_engine::SessionLifecycle) -> &'static str {
    match state {
        osh_engine::SessionLifecycle::Active => "active",
        osh_engine::SessionLifecycle::Closing => "closing",
        osh_engine::SessionLifecycle::Closed => "closed",
    }
}

struct ConnectionEvents {
    state: Mutex<ConnectionEventState>,
}

struct ConnectionEventState {
    sender: tokio::sync::mpsc::Sender<ServeResponse>,
    sequence: u64,
}

impl ConnectionEvents {
    fn new(sender: tokio::sync::mpsc::Sender<ServeResponse>) -> Self {
        Self {
            state: Mutex::new(ConnectionEventState {
                sender,
                sequence: 1,
            }),
        }
    }

    fn emit(
        &self,
        event: EventKind,
        session_id: Option<SessionId>,
        request_id: Option<RequestId>,
        data: Value,
    ) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let seq = state.sequence;
        state.sequence = state.sequence.saturating_add(1);
        let _ = state.sender.try_send(ServeResponse::Event {
            protocol_version: PROTOCOL_VERSION,
            seq,
            event,
            session_id,
            request_id,
            data,
        });
    }

    fn emit_process(&self, event: EventKind, process: ProcessInfo) {
        self.emit(
            event,
            Some(process.session_id),
            Some(process.request_id),
            json!({
                "handle": process.handle,
                "pid": process.pid,
                "process_group": process.process_group,
                "executable": process.executable
            }),
        );
    }
}

impl SessionEventObserver for ConnectionEvents {
    fn on_event(&self, event: SessionEvent) {
        match event {
            SessionEvent::SessionCreated { session_id } => {
                self.emit(
                    EventKind::SessionCreated,
                    Some(session_id),
                    None,
                    Value::Null,
                );
            }
            SessionEvent::ExecutionAccepted {
                session_id,
                request_id,
            } => {
                self.emit(
                    EventKind::ExecutionAccepted,
                    Some(session_id),
                    Some(request_id),
                    Value::Null,
                );
            }
            SessionEvent::ExecutionStarted {
                session_id,
                request_id,
            } => {
                self.emit(
                    EventKind::ExecutionStarted,
                    Some(session_id),
                    Some(request_id),
                    Value::Null,
                );
            }
            SessionEvent::ExecutionFinished {
                session_id,
                request_id,
                ok,
                exit_code,
            } => {
                self.emit(
                    EventKind::ExecutionFinished,
                    Some(session_id),
                    Some(request_id),
                    json!({"ok": ok, "exit_code": exit_code}),
                );
            }
            SessionEvent::ExecutionCancelled {
                session_id,
                request_id,
            } => {
                self.emit(
                    EventKind::ExecutionCancelled,
                    Some(session_id),
                    Some(request_id),
                    Value::Null,
                );
            }
            SessionEvent::SessionClosed { session_id } => {
                self.emit(
                    EventKind::SessionClosed,
                    Some(session_id),
                    None,
                    Value::Null,
                );
            }
        }
    }
}

async fn process_control_response(
    registry: Arc<ProcessRegistry>,
    manager: SessionManager,
    session_id: SessionId,
    request_id: RequestId,
    operation: ProcessOperation,
) -> ExecutionResult {
    let Some(info) = manager.info(&session_id) else {
        return process_failure(
            &session_id,
            &request_id,
            None,
            ProcessControlError::new("unknown_session", "session no longer exists"),
        );
    };
    let cwd = info.cwd;
    match operation {
        ProcessOperation::ProcessList => {
            let processes = registry.list(&session_id);
            process_success(
                &session_id,
                &request_id,
                cwd,
                json!({"processes": processes}),
                format!("{} process(es)\n", processes.len()),
            )
        }
        ProcessOperation::ProcessInspect { handle } => match registry.inspect(&session_id, &handle)
        {
            Some(process) => process_success(
                &session_id,
                &request_id,
                cwd,
                json!({"process": process}),
                format!("{handle}\n"),
            ),
            None => process_failure(
                &session_id,
                &request_id,
                Some(cwd),
                ProcessControlError::new(
                    "process_not_found",
                    format!("process handle `{handle}` is not active in this session"),
                ),
            ),
        },
        ProcessOperation::ProcessKill { handle, force } => {
            match registry.kill(&session_id, &handle, force).await {
                Ok(result) => process_success(
                    &session_id,
                    &request_id,
                    cwd,
                    json!({"kill": result}),
                    format!("signalled {handle}\n"),
                ),
                Err(error) => process_failure(&session_id, &request_id, Some(cwd), error),
            }
        }
    }
}

fn process_success(
    session_id: &SessionId,
    request_id: &RequestId,
    cwd: PathBuf,
    data: Value,
    stdout: String,
) -> ExecutionResult {
    ExecutionResult {
        protocol_version: PROTOCOL_VERSION,
        session_id: Some(session_id.clone()),
        request_id: Some(request_id.clone()),
        ok: true,
        exit_code: 0,
        cwd,
        duration_ms: 0,
        stdout: OutputCapture::message(stdout),
        stderr: OutputCapture::empty(),
        data: Some(data),
        failure: None,
        hint: None,
    }
}

fn process_failure(
    session_id: &SessionId,
    request_id: &RequestId,
    cwd: Option<PathBuf>,
    error: ProcessControlError,
) -> ExecutionResult {
    let failure = ExecutionFailure {
        code: error.code,
        message: error.message,
        hint: error.hint,
    };
    ExecutionResult {
        protocol_version: PROTOCOL_VERSION,
        session_id: Some(session_id.clone()),
        request_id: Some(request_id.clone()),
        ok: false,
        exit_code: 1,
        cwd: cwd.unwrap_or_default(),
        duration_ms: 0,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        data: None,
        hint: failure.hint.clone(),
        failure: Some(failure),
    }
}
