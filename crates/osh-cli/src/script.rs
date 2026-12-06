use std::{fs, io::IsTerminal, path::Path, sync::Arc};

use osh_engine::Engine;
use osh_primitives::NativePrimitiveRunner;
use osh_protocol::{CommandIoMode, ExecutionRequest, SessionPolicy};
use osh_runtime::{NativeProcessRunner, ProcessRegistry, TerminalControl};
use osh_shell::{JobManager, JobSpec, ProgramSegment, is_stopped_result, split_program};

use crate::{
    error::CliError, output::write_result, profile::is_terminal_command, repl,
    session::create_session,
};

pub async fn run(
    path: &Path,
    cwd: &Path,
    policy: SessionPolicy,
    timeout_ms: u64,
    output_limit_bytes: usize,
    max_loop_iterations: usize,
    json: bool,
) -> Result<u8, CliError> {
    let source = fs::read_to_string(path).map_err(CliError::Input)?;
    let mut session = create_session("script", cwd, policy)?;
    session.set_max_loop_iterations(max_loop_iterations);
    let terminal_control = TerminalControl::initialize().ok();
    let registry = Arc::new(ProcessRegistry::default());
    let engine = Engine::new(Arc::new(NativeProcessRunner::with_registry(
        registry.clone(),
    )))
    .with_primitives(Arc::new(NativePrimitiveRunner));
    let jobs = JobManager::with_process_controller(registry);
    let mut last_exit = 0;

    for line in source.lines() {
        let command = line.trim();
        if command.is_empty() {
            continue;
        }
        if let Some(exit_code) =
            repl::run_job_builtin(&jobs, terminal_control.as_ref(), command).await?
        {
            last_exit = exit_code;
            continue;
        }
        let terminal = !json && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        let program = match engine.parse_posix_program(&session, command) {
            Ok(Some(program)) => program,
            Ok(None) => {
                let mut request = ExecutionRequest::posix(command.to_owned());
                request.timeout_ms = timeout_ms;
                request.output_limit_bytes = output_limit_bytes;
                request.io_mode = CommandIoMode::Pipe;
                let result = engine.execute(&mut session, &request).await;
                last_exit = result.exit_code;
                write_result(&result, json)?;
                continue;
            }
            Err(_) => {
                let mut request = ExecutionRequest::posix(command.to_owned());
                request.timeout_ms = timeout_ms;
                request.output_limit_bytes = output_limit_bytes;
                let result = engine.execute(&mut session, &request).await;
                last_exit = result.exit_code;
                write_result(&result, json)?;
                continue;
            }
        };
        let segments = split_program(program);
        if !ProgramSegment::has_background(&segments) {
            let terminal_command = terminal && is_terminal_command(&segments[0].program);
            let mut request = ExecutionRequest::posix(command.to_owned());
            request.timeout_ms = timeout_ms;
            request.output_limit_bytes = output_limit_bytes;
            request.io_mode = if terminal_command {
                CommandIoMode::Terminal
            } else {
                CommandIoMode::Pipe
            };
            let result = engine.execute(&mut session, &request).await;
            last_exit = result.exit_code;
            write_result(&result, json)?;
            continue;
        }
        last_exit = run_segments(
            &engine,
            &jobs,
            &mut session,
            command,
            segments,
            timeout_ms,
            output_limit_bytes,
            terminal,
            json,
        )
        .await?;
    }

    jobs.shutdown().await;
    Ok(last_exit)
}

#[allow(clippy::too_many_arguments)]
async fn run_segments(
    engine: &Engine,
    jobs: &JobManager,
    session: &mut osh_engine::Session,
    source: &str,
    segments: Vec<ProgramSegment>,
    timeout_ms: u64,
    output_limit_bytes: usize,
    terminal: bool,
    json: bool,
) -> Result<u8, CliError> {
    let mut last_exit = 0;
    for segment in segments {
        let terminal_command = terminal && is_terminal_command(&segment.program);
        let mut request = ExecutionRequest::posix(source.to_owned());
        request.timeout_ms = timeout_ms;
        request.output_limit_bytes = output_limit_bytes;
        request.io_mode = if terminal_command {
            CommandIoMode::Terminal
        } else {
            CommandIoMode::Pipe
        };
        if segment.background {
            request.terminal_foreground = false;
            request.kill_on_drop = false;
            let mut job_session = session.clone();
            let job_engine = engine.clone();
            let request_id = request.request_id.clone();
            let cancellation = request.cancellation.clone();
            jobs.spawn(
                JobSpec {
                    command: source.to_owned(),
                    session_id: session.id().clone(),
                    request_id,
                    cancellation,
                    cwd: session.cwd().to_path_buf(),
                    interactive: terminal_command,
                },
                async move {
                    job_engine
                        .execute_program(&mut job_session, &request, segment.program)
                        .await
                },
            );
            last_exit = 0;
            continue;
        }
        let request_id = request.request_id.clone();
        let cancellation = request.cancellation.clone();
        let result = engine
            .execute_program(session, &request, segment.program)
            .await;
        last_exit = result.exit_code;
        if is_stopped_result(&result) {
            jobs.adopt_stopped(JobSpec {
                command: source.to_owned(),
                session_id: session.id().clone(),
                request_id,
                cancellation,
                cwd: session.cwd().to_path_buf(),
                interactive: terminal_command,
            });
        } else {
            write_result(&result, json)?;
        }
    }
    Ok(last_exit)
}
