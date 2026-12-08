use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use osh_parser::parse_posix;
use osh_protocol::{
    Capability, CommandStage, Connector, ExecutionFailure, ExecutionRequest, ExecutionResult,
    OutputCapture, Pipeline, PipelineStageSpec, PrimitiveContext, PrimitiveInvocation,
    PrimitiveOutput, PrimitiveRunner, ProcessRunError, ProcessRunner, ProcessSpec, Program,
    RequestInput, SecurityProfile, SessionOperation, StageCommand, StageRedirects,
    StructuredOperation,
};
use serde_json::json;

use crate::{
    Session,
    control::{self, ControlProgram},
    expand::expand_variables,
};

#[derive(Clone)]
pub struct Engine {
    process_runner: Arc<dyn ProcessRunner>,
    primitive_runner: Option<Arc<dyn PrimitiveRunner>>,
}

enum PreparedPosix {
    Control(ControlProgram),
    Program(Program),
}

impl Engine {
    #[must_use]
    pub fn new(process_runner: Arc<dyn ProcessRunner>) -> Self {
        Self {
            process_runner,
            primitive_runner: None,
        }
    }

    #[must_use]
    pub fn with_primitives(mut self, primitive_runner: Arc<dyn PrimitiveRunner>) -> Self {
        self.primitive_runner = Some(primitive_runner);
        self
    }

    pub async fn execute(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
    ) -> ExecutionResult {
        let started = Instant::now();
        let deadline = started + Duration::from_millis(request.timeout_ms.max(1));
        let program = match &request.input {
            RequestInput::Posix { source } => match self.prepare_posix(session, source) {
                Ok(PreparedPosix::Control(control)) => {
                    return Box::pin(self.execute_control(session, request, control)).await;
                }
                Ok(PreparedPosix::Program(program)) => program,
                Err(error) => {
                    return failed_result(session, 2, error);
                }
            },
            RequestInput::Structured { operation } => match operation {
                StructuredOperation::Session(operation) => Program::builtin(operation.clone()),
                StructuredOperation::Primitive(invocation) => {
                    Program::primitive(invocation.clone())
                }
                StructuredOperation::Process(_) => {
                    return failed_result(
                        session,
                        2,
                        ExecutionFailure::new(
                            "process_control_requires_service",
                            "process control must be routed through the session service",
                        ),
                    );
                }
            },
            RequestInput::Pipeline { stages } => Program::pipeline(
                stages
                    .iter()
                    .map(|stage| CommandStage {
                        command: match stage {
                            PipelineStageSpec::Primitive { operation } => {
                                StageCommand::Primitive(operation.clone())
                            }
                            PipelineStageSpec::External {
                                executable,
                                arguments,
                            } => StageCommand::External(osh_protocol::CommandInvocation::new(
                                executable.clone(),
                                arguments.clone(),
                            )),
                        },
                        redirects: osh_protocol::StageRedirects::default(),
                    })
                    .collect(),
            ),
        };
        if program
            .statements
            .iter()
            .any(|statement| statement.background)
        {
            return failed_result(
                session,
                2,
                ExecutionFailure::new(
                    "background_not_available",
                    "background jobs are not available in this build",
                )
                .with_hint("run the command in the foreground until job control is enabled"),
            );
        }
        self.execute_program_with_deadline(session, request, program, started, deadline)
            .await
    }

    pub fn parse_posix_program(
        &self,
        session: &Session,
        source: &str,
    ) -> Result<Option<Program>, ExecutionFailure> {
        match self.prepare_posix(session, source)? {
            PreparedPosix::Control(_) => Ok(None),
            PreparedPosix::Program(program) => Ok(Some(program)),
        }
    }

    pub async fn execute_program(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        program: Program,
    ) -> ExecutionResult {
        let started = Instant::now();
        let deadline = started + Duration::from_millis(request.timeout_ms.max(1));
        self.execute_program_with_deadline(session, request, program, started, deadline)
            .await
    }

    async fn execute_program_with_deadline(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        program: Program,
        started: Instant,
        deadline: Instant,
    ) -> ExecutionResult {
        let mut last_result = None;
        let mut should_run = true;
        let mut previous_success = true;
        for statement in &program.statements {
            if should_run {
                if request.cancellation.is_cancelled() {
                    return cancelled_result(session);
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return failed_result(
                        session,
                        124,
                        ExecutionFailure::new("timeout", "program deadline exceeded"),
                    );
                }
                let mut statement_request = request.clone();
                statement_request.timeout_ms = u64::try_from(remaining.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                let result = self
                    .execute_pipeline(
                        session,
                        &statement_request,
                        statement.pipeline.clone(),
                        started,
                    )
                    .await;
                previous_success = result.ok;
                session.set_last_exit_code(result.exit_code);
                last_result = Some(result);
            }
            should_run = match statement.connector {
                Connector::Always => true,
                Connector::And => previous_success,
                Connector::Or => !previous_success,
            };
        }
        last_result.unwrap_or_else(|| {
            failed_result(
                session,
                2,
                ExecutionFailure::new("empty_program", "program contains no statements"),
            )
        })
    }

    fn prepare_posix(
        &self,
        session: &Session,
        source: &str,
    ) -> Result<PreparedPosix, ExecutionFailure> {
        if let Some(control) = control::parse(source)
            .or_else(|| control::parse_while(source))
            .or_else(|| control::parse_for(source))
        {
            return Ok(PreparedPosix::Control(control));
        }
        let expanded = expand_variables(source, session)
            .map_err(|message| ExecutionFailure::new("expansion_error", message))?;
        parse_posix(&expanded)
            .map(PreparedPosix::Program)
            .map_err(|error| {
                ExecutionFailure::new("parse_error", error.to_string())
                    .with_hint("quote literal operators and use a supported command form")
            })
    }

    async fn execute_control(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        control: ControlProgram,
    ) -> ExecutionResult {
        match control {
            ControlProgram::If {
                condition,
                then_body,
                else_body,
            } => {
                let condition_result = self.execute_source(session, request, condition).await;
                let body = if condition_result.ok {
                    then_body
                } else {
                    else_body.unwrap_or_default()
                };
                if body.trim().is_empty() {
                    condition_result
                } else {
                    self.execute_source(session, request, body).await
                }
            }
            ControlProgram::While { condition, body } => {
                let mut accumulated = None;
                for _ in 0..session.max_loop_iterations() {
                    let condition_result = self
                        .execute_source(session, request, condition.clone())
                        .await;
                    if !condition_result.ok {
                        if let Some(result) = accumulated {
                            return result;
                        }
                        let mut empty_success = condition_result;
                        empty_success.ok = true;
                        empty_success.exit_code = 0;
                        empty_success.failure = None;
                        empty_success.hint = None;
                        return empty_success;
                    }
                    append_result(&mut accumulated, &condition_result);
                    let body_result = self.execute_source(session, request, body.clone()).await;
                    append_result(&mut accumulated, &body_result);
                }
                failed_result(
                    session,
                    124,
                    ExecutionFailure::new(
                        "loop_limit_exceeded",
                        format!(
                            "while loop exceeded {} iterations",
                            session.max_loop_iterations()
                        ),
                    ),
                )
            }
            ControlProgram::For {
                variable,
                words,
                body,
            } => {
                let expanded = expand_variables(&words.join(" "), session).unwrap_or_default();
                let values = control::glob_words(
                    &expanded
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                    session.cwd(),
                );
                let mut accumulated = None;
                let mut last_result = None;
                for value in values {
                    session.set_environment(variable.clone(), value);
                    let body_result = self.execute_source(session, request, body.clone()).await;
                    append_result(&mut accumulated, &body_result);
                    last_result = Some(body_result);
                }
                accumulated.or(last_result).unwrap_or_else(|| {
                    failed_result(
                        session,
                        0,
                        ExecutionFailure::new("empty_for", "for loop has no values"),
                    )
                })
            }
        }
    }

    async fn execute_source(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        source: String,
    ) -> ExecutionResult {
        let mut nested = request.clone();
        nested.input = RequestInput::Posix { source };
        Box::pin(self.execute(session, &nested)).await
    }

    async fn execute_pipeline(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        pipeline: Pipeline,
        started: Instant,
    ) -> ExecutionResult {
        let policy_cwd = match execution_cwd(session, request) {
            Ok(cwd) => cwd,
            Err(error) => return failed_result(session, 2, error),
        };
        if let Err(error) = validate_program_access(session, &pipeline, &policy_cwd) {
            return failed_result(session, 2, error);
        }
        match classify_pipeline(&pipeline) {
            Ok(ProgramRoute::Builtin(operation)) => {
                execute_builtin(session, request, operation, started)
            }
            Ok(ProgramRoute::Primitive(invocation)) => {
                self.execute_primitive(session, request, invocation, started)
                    .await
            }
            Ok(ProgramRoute::PrimitivePipeline {
                primitive,
                external_stages,
            }) => {
                self.execute_primitive_pipeline(
                    session,
                    request,
                    primitive,
                    external_stages,
                    started,
                )
                .await
            }
            Ok(ProgramRoute::External) => {
                self.execute_external(session, request, pipeline, None, started)
                    .await
            }
            Err(error) => failed_result(session, 2, error),
        }
    }

    async fn invoke_primitive(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        invocation: &PrimitiveInvocation,
    ) -> Result<(std::path::PathBuf, PrimitiveOutput), ExecutionFailure> {
        let Some(primitive_runner) = self.primitive_runner.as_ref() else {
            return Err(ExecutionFailure::new(
                "primitive_runner_unavailable",
                "no primitive runner is configured",
            ));
        };
        let cwd = execution_cwd(session, request)?;
        match invocation {
            PrimitiveInvocation::FsMove {
                source,
                destination,
                ..
            } => {
                session
                    .snapshot_before_write(&resolve_under(&cwd, source))
                    .map_err(policy_failure)?;
                session
                    .snapshot_before_write(&resolve_under(&cwd, destination))
                    .map_err(policy_failure)?;
            }
            PrimitiveInvocation::FsCopy { destination, .. } => {
                session
                    .snapshot_before_write(&resolve_under(&cwd, destination))
                    .map_err(policy_failure)?;
            }
            PrimitiveInvocation::FsPatch { path, .. }
            | PrimitiveInvocation::FsWrite { path, .. }
            | PrimitiveInvocation::FsDelete { path }
            | PrimitiveInvocation::FsMkdir { path } => {
                session
                    .snapshot_before_write(&resolve_under(&cwd, path))
                    .map_err(policy_failure)?;
            }
            _ => {}
        }
        let context = PrimitiveContext {
            cwd: cwd.clone(),
            workspace_root: session
                .policy()
                .workspace_root()
                .map(std::path::Path::to_path_buf),
            artifact_dir: session.artifact_dir().to_path_buf(),
            output_limit_bytes: request.output_limit_bytes,
        };
        primitive_runner
            .execute(&context, invocation)
            .await
            .map(|output| (cwd, output))
            .map_err(|error| ExecutionFailure {
                code: error.code,
                message: error.message,
                hint: error.hint,
            })
    }

    async fn execute_primitive(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        invocation: &PrimitiveInvocation,
        started: Instant,
    ) -> ExecutionResult {
        match self.invoke_primitive(session, request, invocation).await {
            Ok((cwd, output)) => ExecutionResult {
                protocol_version: osh_protocol::PROTOCOL_VERSION,
                session_id: Some(session.id().clone()),
                request_id: Some(request.request_id.clone()),
                ok: true,
                exit_code: 0,
                cwd,
                duration_ms: started.elapsed().as_millis() as u64,
                stdout: output.stdout,
                stderr: OutputCapture::empty(),
                data: Some(output.data),
                failure: None,
                hint: None,
            },
            Err(error) => failed_result(session, 1, error),
        }
    }

    async fn execute_primitive_pipeline(
        &self,
        session: &mut Session,
        request: &ExecutionRequest,
        primitive: &PrimitiveInvocation,
        external_stages: Vec<CommandStage>,
        started: Instant,
    ) -> ExecutionResult {
        let (_, primitive_output) = match self.invoke_primitive(session, request, primitive).await {
            Ok(output) => output,
            Err(error) => return failed_result(session, 1, error),
        };
        let pipeline = Pipeline {
            stages: external_stages,
        };
        self.execute_external(
            session,
            request,
            pipeline,
            Some(primitive_output.bytes),
            started,
        )
        .await
    }

    async fn execute_external(
        &self,
        session: &Session,
        request: &ExecutionRequest,
        pipeline: Pipeline,
        stdin: Option<Vec<u8>>,
        started: Instant,
    ) -> ExecutionResult {
        let cwd = match execution_cwd(session, request) {
            Ok(cwd) => cwd,
            Err(error) => return failed_result(session, 2, error),
        };
        let mut environment = session.environment().clone();
        environment.extend(request.environment.clone());
        let spec = ProcessSpec {
            pipeline,
            session_id: session.id().clone(),
            request_id: request.request_id.clone(),
            cwd: cwd.clone(),
            environment,
            inherit_environment: session.policy().profile() == SecurityProfile::Local,
            stdin,
            workspace_root: session
                .policy()
                .workspace_root()
                .map(std::path::Path::to_path_buf),
            artifact_dir: Some(session.artifact_dir().to_path_buf()),
            io_mode: request.io_mode,
            terminal_foreground: request.terminal_foreground,
            kill_on_drop: request.kill_on_drop,
            cancellation: request.cancellation.clone(),
            timeout_ms: request.timeout_ms,
            output_limit_bytes: request.output_limit_bytes,
        };

        match self.process_runner.run(spec).await {
            Ok(output) => {
                let failure = output.failure.clone().or_else(|| {
                    output.stopped.then(|| {
                        ExecutionFailure::new("job_stopped", "command was stopped")
                            .with_hint("use `jobs`, then `fg %N` or `bg %N` to continue")
                    })
                });
                let ok = output.exit_code == 0 && failure.is_none();
                ExecutionResult {
                    protocol_version: osh_protocol::PROTOCOL_VERSION,
                    session_id: Some(session.id().clone()),
                    request_id: Some(request.request_id.clone()),
                    ok,
                    exit_code: output.exit_code,
                    cwd,
                    duration_ms: started.elapsed().as_millis() as u64,
                    stdout: output.stdout,
                    stderr: output.stderr,
                    data: None,
                    failure,
                    hint: output.hint,
                }
            }
            Err(error) => {
                let (exit_code, code) = match &error {
                    ProcessRunError::Spawn(_) => (127, "spawn_error"),
                    ProcessRunError::Io(_) => (1, "process_io_error"),
                    ProcessRunError::Redirection(_) => (1, "redirection_error"),
                };
                failed_result(
                    session,
                    exit_code,
                    ExecutionFailure::new(code, error.to_string()),
                )
            }
        }
    }
}

fn append_result(accumulated: &mut Option<ExecutionResult>, next: &ExecutionResult) {
    let Some(accumulated) = accumulated else {
        *accumulated = Some(next.clone());
        return;
    };
    accumulated.stdout.text.push_str(&next.stdout.text);
    accumulated.stdout.bytes = accumulated.stdout.bytes.saturating_add(next.stdout.bytes);
    accumulated.stdout.truncated |= next.stdout.truncated;
    accumulated.stderr.text.push_str(&next.stderr.text);
    accumulated.stderr.bytes = accumulated.stderr.bytes.saturating_add(next.stderr.bytes);
    accumulated.stderr.truncated |= next.stderr.truncated;
}

enum ProgramRoute<'a> {
    Builtin(&'a SessionOperation),
    Primitive(&'a PrimitiveInvocation),
    PrimitivePipeline {
        primitive: &'a PrimitiveInvocation,
        external_stages: Vec<CommandStage>,
    },
    External,
}

fn classify_pipeline(pipeline: &Pipeline) -> Result<ProgramRoute<'_>, ExecutionFailure> {
    let stages = &pipeline.stages;
    if stages.is_empty() {
        return Err(unsupported_program_context(
            "pipeline must contain at least one stage",
        ));
    }
    if stages.len() == 1 {
        let stage = &stages[0];
        return match &stage.command {
            StageCommand::External(_) => Ok(ProgramRoute::External),
            StageCommand::Builtin(_) | StageCommand::Primitive(_)
                if stage.redirects != osh_protocol::StageRedirects::default() =>
            {
                Err(unsupported_program_context(
                    "builtins and primitives cannot use file redirection yet",
                ))
            }
            StageCommand::Builtin(operation) => Ok(ProgramRoute::Builtin(operation)),
            StageCommand::Primitive(invocation) => Ok(ProgramRoute::Primitive(invocation)),
        };
    }

    if stages
        .iter()
        .all(|stage| matches!(stage.command, StageCommand::External(_)))
    {
        return Ok(ProgramRoute::External);
    }

    let StageCommand::Primitive(primitive) = &stages[0].command else {
        return Err(unsupported_program_context(
            "mixed pipelines currently require a primitive as the first stage",
        ));
    };
    if stages[0].redirects != osh_protocol::StageRedirects::default() {
        return Err(unsupported_program_context(
            "a pipeline primitive cannot use file redirection",
        ));
    }
    if !is_read_only_primitive(primitive) {
        return Err(unsupported_program_context(
            "mutating primitives cannot enter a pipeline",
        ));
    }
    if stages[1..]
        .iter()
        .any(|stage| !matches!(stage.command, StageCommand::External(_)))
    {
        return Err(unsupported_program_context(
            "mixed pipelines currently support one primitive followed only by external stages",
        ));
    }
    Ok(ProgramRoute::PrimitivePipeline {
        primitive,
        external_stages: stages[1..].to_vec(),
    })
}

fn is_read_only_primitive(invocation: &PrimitiveInvocation) -> bool {
    matches!(
        invocation,
        PrimitiveInvocation::FsRead { .. }
            | PrimitiveInvocation::CodeSearch { .. }
            | PrimitiveInvocation::OutputRead { .. }
            | PrimitiveInvocation::OutputTail { .. }
    )
}

fn unsupported_program_context(message: &str) -> ExecutionFailure {
    ExecutionFailure::new("unsupported_command_context", message)
}

fn execution_cwd(
    session: &Session,
    request: &ExecutionRequest,
) -> Result<std::path::PathBuf, ExecutionFailure> {
    let cwd = match request.cwd.clone() {
        Some(path) if path.is_absolute() => path,
        Some(path) => session.cwd().join(path),
        None => session.cwd().into(),
    };
    if !cwd.is_dir() {
        return Err(ExecutionFailure::new(
            "invalid_cwd",
            format!("cwd is not a directory: {}", cwd.display()),
        ));
    }
    session.check_read_path(&cwd).map_err(policy_failure)
}

fn validate_program_access(
    session: &Session,
    pipeline: &Pipeline,
    cwd: &std::path::Path,
) -> Result<(), ExecutionFailure> {
    for stage in &pipeline.stages {
        match &stage.command {
            StageCommand::External(_) => session
                .require(Capability::ExecuteCommand)
                .map_err(policy_failure)?,
            StageCommand::Builtin(_) => {}
            StageCommand::Primitive(invocation) => {
                let capability = match invocation {
                    PrimitiveInvocation::FsRead { .. } | PrimitiveInvocation::CodeSearch { .. } => {
                        Capability::ReadWorkspace
                    }
                    PrimitiveInvocation::FsStat { .. } | PrimitiveInvocation::FsList { .. } => {
                        Capability::ReadWorkspace
                    }
                    PrimitiveInvocation::OutputRead { .. }
                    | PrimitiveInvocation::OutputTail { .. } => Capability::ReadWorkspace,
                    PrimitiveInvocation::FsPatch { .. }
                    | PrimitiveInvocation::FsWrite { .. }
                    | PrimitiveInvocation::FsDelete { .. }
                    | PrimitiveInvocation::FsMkdir { .. }
                    | PrimitiveInvocation::FsMove { .. }
                    | PrimitiveInvocation::FsCopy { .. } => Capability::WriteWorkspace,
                };
                session.require(capability).map_err(policy_failure)?;
            }
        }
        validate_redirects(session, cwd, &stage.redirects)?;
    }
    Ok(())
}

fn validate_redirects(
    session: &Session,
    cwd: &std::path::Path,
    redirects: &StageRedirects,
) -> Result<(), ExecutionFailure> {
    if let Some(path) = &redirects.stdin {
        session
            .require(Capability::ReadWorkspace)
            .map_err(policy_failure)?;
        session
            .check_read_path(&resolve_under(cwd, path))
            .map_err(policy_failure)?;
    }
    for redirect in [&redirects.stdout, &redirects.stderr].into_iter().flatten() {
        session
            .require(Capability::WriteWorkspace)
            .map_err(policy_failure)?;
        session
            .check_write_path(&resolve_under(cwd, &redirect.path))
            .map_err(policy_failure)?;
    }
    Ok(())
}

fn resolve_under(cwd: &std::path::Path, path: &std::path::Path) -> std::path::PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn policy_failure(error: crate::session::SessionError) -> ExecutionFailure {
    let code = match &error {
        crate::session::SessionError::CapabilityDenied(_) => "policy_denied",
        crate::session::SessionError::PathOutsideWorkspace(_)
        | crate::session::SessionError::OutsideWorkspace(_) => "path_outside_workspace",
        _ => "policy_error",
    };
    ExecutionFailure::new(code, error.to_string())
}

fn execute_builtin(
    session: &mut Session,
    request: &ExecutionRequest,
    operation: &SessionOperation,
    started: Instant,
) -> ExecutionResult {
    let outcome = match operation {
        SessionOperation::Pwd => Ok((session.cwd().to_path_buf(), None)),
        SessionOperation::Cd { path } => {
            let path = path
                .clone()
                .or_else(|| {
                    session
                        .environment()
                        .get("HOME")
                        .map(std::path::PathBuf::from)
                })
                .or_else(|| {
                    request
                        .environment
                        .get("HOME")
                        .map(std::path::PathBuf::from)
                });
            match path {
                Some(path) => session
                    .change_directory(path)
                    .map(|()| (session.cwd().to_path_buf(), None))
                    .map_err(|error| ExecutionFailure::new("invalid_cd", error.to_string())),
                None => Err(ExecutionFailure::new(
                    "invalid_cd",
                    "cd without a path requires HOME in the session environment",
                )),
            }
        }
        SessionOperation::Export { key, value } => {
            if key.is_empty() || key.contains('=') {
                Err(ExecutionFailure::new(
                    "invalid_export",
                    "export key must be non-empty and must not contain `=`",
                ))
            } else {
                session.set_environment(key.clone(), value.clone());
                Ok((session.cwd().to_path_buf(), Some(json!({ "key": key }))))
            }
        }
        SessionOperation::Unset { key } => {
            session.unset_environment(key);
            Ok((session.cwd().to_path_buf(), Some(json!({ "key": key }))))
        }
        SessionOperation::TxBegin => session
            .begin_transaction()
            .map(|()| {
                (
                    session.cwd().to_path_buf(),
                    Some(json!({ "transaction": "active" })),
                )
            })
            .map_err(|error| ExecutionFailure::new("transaction_error", error.to_string())),
        SessionOperation::TxCommit => session
            .commit_transaction()
            .map(|count| {
                (
                    session.cwd().to_path_buf(),
                    Some(json!({ "transaction": "committed", "files": count })),
                )
            })
            .map_err(|error| ExecutionFailure::new("transaction_error", error.to_string())),
        SessionOperation::TxPreview { max_bytes } => {
            let budget = max_bytes
                .unwrap_or(request.output_limit_bytes)
                .min(request.output_limit_bytes);
            session
                .preview_transaction(budget)
                .map(|preview| (session.cwd().to_path_buf(), Some(preview)))
                .map_err(|error| ExecutionFailure::new("transaction_error", error.to_string()))
        }
        SessionOperation::TxRollback => session
            .rollback_transaction()
            .map(|count| {
                (
                    session.cwd().to_path_buf(),
                    Some(json!({ "transaction": "rolled_back", "files": count })),
                )
            })
            .map_err(|error| ExecutionFailure::new("transaction_error", error.to_string())),
    };

    match outcome {
        Ok((cwd, data)) => {
            let stdout = match operation {
                SessionOperation::Pwd => OutputCapture {
                    text: format!("{}\n", cwd.display()),
                    bytes: cwd.to_string_lossy().len() as u64 + 1,
                    truncated: false,
                    artifact: None,
                },
                SessionOperation::Cd { .. }
                | SessionOperation::Export { .. }
                | SessionOperation::Unset { .. } => OutputCapture::empty(),
                SessionOperation::TxBegin => OutputCapture::message("transaction active\n"),
                SessionOperation::TxCommit => OutputCapture::message(format!(
                    "committed {} file(s)\n",
                    data.as_ref()
                        .and_then(|value| value.get("files"))
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                )),
                SessionOperation::TxPreview { .. } => transaction_preview_output(data.as_ref()),
                SessionOperation::TxRollback => OutputCapture::message(format!(
                    "rolled back {} file(s)\n",
                    data.as_ref()
                        .and_then(|value| value.get("files"))
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                )),
            };
            ExecutionResult {
                protocol_version: osh_protocol::PROTOCOL_VERSION,
                session_id: Some(session.id().clone()),
                request_id: Some(request.request_id.clone()),
                ok: true,
                exit_code: 0,
                cwd,
                duration_ms: started.elapsed().as_millis() as u64,
                stdout,
                stderr: OutputCapture::empty(),
                data: Some(
                    data.unwrap_or_else(|| json!({ "cwd": session.cwd().to_string_lossy() })),
                ),
                failure: None,
                hint: None,
            }
        }
        Err(error) => failed_result(session, 1, error),
    }
}

fn transaction_preview_output(data: Option<&serde_json::Value>) -> OutputCapture {
    let Some(data) = data else {
        return OutputCapture::message("transaction preview unavailable\n");
    };
    let files = data
        .get("files")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let changed = data
        .get("changed")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let entries = data
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut text = format!("transaction preview: {changed} changed of {files} tracked path(s)\n");
    for entry in entries {
        let change = entry
            .get("change")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("changed");
        let path = entry
            .get("path")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("<unknown>");
        text.push_str(&format!("{change} {path}\n"));
        if let Some(diff) = entry.get("diff").and_then(serde_json::Value::as_str) {
            text.push_str(diff);
            if !diff.ends_with('\n') {
                text.push('\n');
            }
        } else if let Some(reason) = entry
            .get("diff_omitted")
            .and_then(serde_json::Value::as_str)
        {
            text.push_str(&format!("  diff omitted: {reason}\n"));
        }
        if entry
            .get("truncated")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            text.push_str("  diff truncated\n");
        }
    }
    OutputCapture {
        bytes: text.len() as u64,
        text,
        truncated: data
            .get("truncated")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        artifact: None,
    }
}

fn failed_result(session: &Session, exit_code: u8, failure: ExecutionFailure) -> ExecutionResult {
    let hint = failure.hint.clone();
    ExecutionResult {
        protocol_version: osh_protocol::PROTOCOL_VERSION,
        session_id: Some(session.id().clone()),
        request_id: None,
        ok: false,
        exit_code,
        cwd: session.cwd().to_path_buf(),
        duration_ms: 0,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        data: None,
        failure: Some(failure),
        hint,
    }
}

fn cancelled_result(session: &Session) -> ExecutionResult {
    failed_result(
        session,
        130,
        ExecutionFailure::new("cancelled", "program was cancelled"),
    )
}
