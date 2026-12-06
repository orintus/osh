use std::{
    collections::VecDeque,
    fmt::Write as _,
    fs::{File, OpenOptions},
    io::{IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Command as StdCommand, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use os_pipe::{PipeReader, pipe};
use osh_protocol::{
    BoxFuture, CommandIoMode, ExecutionFailure, FileRedirect, OutputArtifact, OutputCapture,
    OutputLimits, ProcessOutput, ProcessRunError, ProcessRunner, ProcessSpec, ProcessState,
    RequestId, SessionId, StageCommand, StageRedirects,
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    task::JoinHandle,
};

use sha2::{Digest, Sha256};

use crate::{ProcessRegistry, TerminalControl};

static ARTIFACT_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default)]
pub struct NativeProcessRunner {
    registry: Option<Arc<ProcessRegistry>>,
}

impl NativeProcessRunner {
    #[must_use]
    pub fn with_registry(registry: Arc<ProcessRegistry>) -> Self {
        Self {
            registry: Some(registry),
        }
    }
}

impl ProcessRunner for NativeProcessRunner {
    fn run(&self, spec: ProcessSpec) -> BoxFuture<'_, Result<ProcessOutput, ProcessRunError>> {
        let registry = self.registry.clone();
        Box::pin(async move { run_native(spec, registry).await })
    }
}

async fn run_native(
    spec: ProcessSpec,
    registry: Option<Arc<ProcessRegistry>>,
) -> Result<ProcessOutput, ProcessRunError> {
    if spec.timeout_ms == 0 {
        return Err(ProcessRunError::Spawn(
            "timeout_ms must be greater than zero".to_owned(),
        ));
    }
    if spec.pipeline.stages.is_empty() {
        return Err(ProcessRunError::Spawn(
            "pipeline must contain at least one stage".to_owned(),
        ));
    }
    if spec.io_mode == CommandIoMode::Pty {
        return tokio::task::spawn_blocking(move || run_pty(spec, registry))
            .await
            .map_err(|error| ProcessRunError::Io(error.to_string()))?;
    }
    if spec.io_mode == CommandIoMode::Terminal {
        return run_terminal(spec, registry).await;
    }

    let registered = RegisteredProcesses::new(registry, spec.request_id.clone());
    let started = Instant::now();
    let limits = OutputLimits::from_max_bytes(spec.output_limit_bytes);
    let artifact_dir = spec.artifact_dir.clone();
    let stage_count = spec.pipeline.stages.len();
    let mut children = Vec::with_capacity(stage_count);
    let mut stderr_tasks = Vec::with_capacity(stage_count);
    let mut final_stdout_task: Option<JoinHandle<std::io::Result<OutputCapture>>> = None;
    let mut stdin_task: Option<JoinHandle<std::io::Result<()>>> = None;
    let mut previous_stdout: Option<Stdio> = None;

    for (index, stage) in spec.pipeline.stages.iter().enumerate() {
        let is_last = index + 1 == stage_count;
        let StageCommand::External(invocation) = &stage.command else {
            abort_tasks(&mut stderr_tasks);
            if let Some(task) = final_stdout_task.take() {
                task.abort();
            }
            terminate_children(&mut children);
            reap_children(&mut children).await?;
            return Err(ProcessRunError::Spawn(
                "builtin reached the external process runner".to_owned(),
            ));
        };
        let mut command = Command::new(&invocation.executable);
        command
            .args(&invocation.arguments)
            .current_dir(&spec.cwd)
            .envs(&spec.environment)
            .kill_on_drop(spec.kill_on_drop);

        let input_data = if let Some(data) = &stage.redirects.stdin_data {
            Some(data.as_bytes().to_vec())
        } else if index == 0
            && stage.redirects.stdin.is_none()
            && stage.redirects.stdin_data.is_none()
        {
            spec.stdin.clone()
        } else {
            None
        };
        let prepared = match prepare_stdio(
            &spec.cwd,
            spec.workspace_root.as_deref(),
            &stage.redirects,
            &mut previous_stdout,
        ) {
            Ok(stdio) => stdio,
            Err(error) => {
                abort_tasks(&mut stderr_tasks);
                if let Some(task) = final_stdout_task.take() {
                    task.abort();
                }
                terminate_children(&mut children);
                reap_children(&mut children).await?;
                return Err(error);
            }
        };
        command
            .stdin(if input_data.is_some() {
                Stdio::piped()
            } else {
                prepared.stdin
            })
            .stdout(prepared.stdout)
            .stderr(prepared.stderr);

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;

            command.as_std_mut().process_group(0);
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                abort_tasks(&mut stderr_tasks);
                if let Some(task) = final_stdout_task.take() {
                    task.abort();
                }
                terminate_children(&mut children);
                reap_children(&mut children).await?;
                return Err(ProcessRunError::Spawn(format!(
                    "{}: {error}",
                    invocation.executable
                )));
            }
        };
        registered.register(
            child
                .id()
                .ok_or_else(|| ProcessRunError::Io("spawned process has no id".to_owned()))?,
            &spec.session_id,
            &invocation.executable,
        );

        if !stage.redirects.stderr_to_stdout
            && let Some(stderr) = child.stderr.take()
        {
            stderr_tasks.push(tokio::spawn(capture_limited(
                stderr,
                limits,
                artifact_dir.clone(),
                format!("stderr-{index}"),
            )));
        }
        if let Some(input_data) = input_data {
            let mut child_stdin = child
                .stdin
                .take()
                .ok_or_else(|| ProcessRunError::Io("failed to capture stdin".to_owned()))?;
            stdin_task = Some(tokio::spawn(async move {
                child_stdin.write_all(&input_data).await?;
                child_stdin.shutdown().await
            }));
        }
        if let Some(reader) = prepared.merged_stdout {
            if is_last {
                let artifact_dir = artifact_dir.clone();
                final_stdout_task = Some(tokio::task::spawn_blocking(move || {
                    capture_limited_sync(reader, limits, artifact_dir, "stdout".to_owned())
                }));
            } else {
                previous_stdout = Some(Stdio::from(reader));
            }
        } else if is_last {
            if let Some(stdout) = child.stdout.take() {
                final_stdout_task = Some(tokio::spawn(capture_limited(
                    stdout,
                    limits,
                    artifact_dir.clone(),
                    "stdout".to_owned(),
                )));
            }
        } else {
            previous_stdout = child
                .stdout
                .take()
                .map(TryInto::try_into)
                .transpose()
                .map_err(|error: std::io::Error| ProcessRunError::Io(error.to_string()))?;
        }
        children.push(child);
    }

    let timeout = Duration::from_millis(spec.timeout_ms);
    let wait_operation = async {
        let mut statuses = Vec::with_capacity(children.len());
        for child in &mut children {
            statuses.push(
                child
                    .wait()
                    .await
                    .map_err(|error| ProcessRunError::Io(error.to_string()))?,
            );
        }
        Ok::<_, ProcessRunError>(statuses)
    };
    let (statuses, timed_out, cancelled) = tokio::select! {
        result = tokio::time::timeout(timeout, wait_operation) => match result {
            Ok(result) => (result?, false, false),
            Err(_) => {
                terminate_children(&mut children);
                let statuses = reap_children(&mut children).await?;
                (statuses, true, false)
            }
        },
        _ = spec.cancellation.cancelled() => {
            terminate_children(&mut children);
            let statuses = reap_children(&mut children).await?;
            (statuses, false, true)
        }
    };

    let stderr = join_stderr(stderr_tasks).await?;
    if let Some(task) = stdin_task {
        match task.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::BrokenPipe => {}
            Ok(Err(error)) => return Err(ProcessRunError::Io(error.to_string())),
            Err(error) => return Err(ProcessRunError::Io(error.to_string())),
        }
    }
    let stdout = match final_stdout_task {
        Some(task) => task
            .await
            .map_err(|error| ProcessRunError::Io(error.to_string()))?
            .map_err(|error| ProcessRunError::Io(error.to_string()))?,
        None => OutputCapture::empty(),
    };
    let final_status = statuses
        .last()
        .ok_or_else(|| ProcessRunError::Io("pipeline produced no exit status".to_owned()))?;
    let exit_code = if cancelled {
        130
    } else if timed_out {
        124
    } else {
        normalized_exit_code(final_status)
    };
    let failure = if cancelled {
        Some(
            ExecutionFailure::new("cancelled", "command was cancelled")
                .with_hint("no retry is necessary unless the operation was required"),
        )
    } else if timed_out {
        Some(
            ExecutionFailure::new(
                "timeout",
                format!(
                    "pipeline exceeded timeout of {} ms and all process groups were terminated",
                    spec.timeout_ms
                ),
            )
            .with_hint("increase --timeout-ms or run non-interactive, bounded commands"),
        )
    } else {
        None
    };
    let hint = failure
        .as_ref()
        .and_then(|failure| failure.hint.clone())
        .or_else(|| {
            (started.elapsed() > timeout).then(|| {
                "pipeline completed near the configured timeout; check whether a stage may block"
                    .to_owned()
            })
        });

    Ok(ProcessOutput {
        exit_code,
        stopped: false,
        stdout,
        stderr,
        failure,
        hint,
    })
}

async fn run_terminal(
    spec: ProcessSpec,
    registry: Option<Arc<ProcessRegistry>>,
) -> Result<ProcessOutput, ProcessRunError> {
    if spec.stdin.is_some() {
        return Err(ProcessRunError::Spawn(
            "terminal mode does not support supplied stdin".to_owned(),
        ));
    }
    let stage_count = spec.pipeline.stages.len();
    let mut children = Vec::with_capacity(stage_count);
    let mut previous_stdout: Option<Stdio> = None;
    let mut registered = RegisteredProcesses::new(registry, spec.request_id.clone());
    let mut process_group = None;
    let mut pids = Vec::with_capacity(stage_count);

    for (index, stage) in spec.pipeline.stages.iter().enumerate() {
        let StageCommand::External(invocation) = &stage.command else {
            cleanup_terminal_group(process_group, &pids).await;
            return Err(ProcessRunError::Spawn(
                "terminal mode currently supports only external commands".to_owned(),
            ));
        };
        if stage.redirects != StageRedirects::default() {
            cleanup_terminal_group(process_group, &pids).await;
            return Err(ProcessRunError::Spawn(
                "terminal pipeline redirection is not implemented yet".to_owned(),
            ));
        }

        let is_last = index + 1 == stage_count;
        let mut command = StdCommand::new(&invocation.executable);
        command
            .args(&invocation.arguments)
            .current_dir(&spec.cwd)
            .envs(&spec.environment)
            .stdin(previous_stdout.take().unwrap_or_else(Stdio::inherit))
            .stdout(if is_last {
                Stdio::inherit()
            } else {
                Stdio::piped()
            })
            .stderr(Stdio::inherit());
        if !spec.inherit_environment {
            command.env_clear();
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(i32::try_from(process_group.unwrap_or(0)).map_err(|error| {
                ProcessRunError::Io(format!("process group is out of range: {error}"))
            })?);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                cleanup_terminal_group(process_group, &pids).await;
                return Err(ProcessRunError::Spawn(format!(
                    "{}: {error}",
                    invocation.executable
                )));
            }
        };
        let pid = child.id();
        let group = process_group.unwrap_or(pid);
        process_group = Some(group);
        pids.push(pid);
        registered.register_grouped(pid, &spec.session_id, group, &invocation.executable);
        if !is_last {
            let stdout = child.stdout.take().ok_or_else(|| {
                ProcessRunError::Io("failed to capture terminal pipeline stdout".to_owned())
            })?;
            let fd = std::os::fd::OwnedFd::from(stdout);
            previous_stdout = Some(Stdio::from(fd));
        }
        children.push(child);
    }

    let process_group = process_group.ok_or_else(|| {
        ProcessRunError::Io("terminal pipeline produced no process group".to_owned())
    })?;
    let _foreground = if spec.terminal_foreground {
        Some(
            TerminalControl::current()
                .and_then(|control| control.foreground(process_group))
                .map_err(|error| ProcessRunError::Io(error.to_string()))?,
        )
    } else {
        None
    };
    let wait_pids = pids.clone();
    let mut wait_task =
        tokio::task::spawn_blocking(move || wait_terminal_group(process_group, wait_pids));
    let (outcome, cancelled) = tokio::select! {
        result = &mut wait_task => {
            (result.map_err(|error| ProcessRunError::Io(error.to_string()))??, false)
        }
        _ = spec.cancellation.cancelled() => {
            terminate_terminal_group(process_group);
            (
                (&mut wait_task)
                    .await
                    .map_err(|error| ProcessRunError::Io(error.to_string()))??,
                true,
            )
        }
    };
    drop(children);
    if let Some(registry) = registered.registry.as_ref() {
        registry.unregister_pids(&spec.request_id, &outcome.exited_pids);
    }
    if outcome.stopped.is_some() {
        registered.keep();
        if let Some(registry) = registered.registry.as_ref() {
            registry.mark_request_state(&spec.request_id, ProcessState::Stopped);
        }
    }
    let exit_code = if cancelled { 130 } else { outcome.exit_code };
    let failure = cancelled.then(|| {
        ExecutionFailure::new("cancelled", "command was cancelled")
            .with_hint("no retry is necessary unless the operation was required")
    });
    Ok(ProcessOutput {
        exit_code,
        stopped: outcome.stopped.is_some(),
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        failure,
        hint: None,
    })
}

struct TerminalWaitOutcome {
    exit_code: u8,
    stopped: Option<i32>,
    exited_pids: Vec<u32>,
}

fn wait_terminal_group(
    process_group: u32,
    mut pending: Vec<u32>,
) -> Result<TerminalWaitOutcome, ProcessRunError> {
    use nix::{
        errno::Errno,
        sys::wait::{WaitPidFlag, WaitStatus, waitpid},
        unistd::Pid,
    };

    let process_group =
        i32::try_from(process_group).map_err(|error| ProcessRunError::Io(error.to_string()))?;
    let mut final_status = 1;
    let mut exited_pids = Vec::new();
    while !pending.is_empty() {
        let status = match waitpid(
            Pid::from_raw(-process_group),
            Some(WaitPidFlag::WUNTRACED | WaitPidFlag::WCONTINUED),
        ) {
            Ok(status) => status,
            Err(Errno::EINTR) => continue,
            Err(error) => {
                return Err(ProcessRunError::Io(format!(
                    "failed to wait for terminal process group {process_group}: {error}"
                )));
            }
        };
        match status {
            WaitStatus::Exited(pid, code) => {
                final_status = u8::try_from(code).unwrap_or((code.rem_euclid(256)) as u8);
                exited_pids.push(pid.as_raw() as u32);
                pending.retain(|pending_pid| *pending_pid != pid.as_raw() as u32);
            }
            WaitStatus::Signaled(pid, signal, _) => {
                final_status = u8::try_from(128 + signal as i32).unwrap_or(255);
                exited_pids.push(pid.as_raw() as u32);
                pending.retain(|pending_pid| *pending_pid != pid.as_raw() as u32);
            }
            WaitStatus::Stopped(_, signal) => {
                return Ok(TerminalWaitOutcome {
                    exit_code: u8::try_from(128 + signal as i32).unwrap_or(148),
                    stopped: Some(signal as i32),
                    exited_pids,
                });
            }
            WaitStatus::Continued(_) => {}
            _ => {}
        }
    }
    Ok(TerminalWaitOutcome {
        exit_code: final_status,
        stopped: None,
        exited_pids,
    })
}

fn terminate_terminal_group(process_group: u32) {
    use nix::{
        sys::signal::{Signal, killpg},
        unistd::Pid,
    };
    if let Ok(process_group) = i32::try_from(process_group) {
        let _ = killpg(Pid::from_raw(process_group), Signal::SIGKILL);
    }
}

async fn cleanup_terminal_group(process_group: Option<u32>, pids: &[u32]) {
    let Some(process_group) = process_group else {
        return;
    };
    terminate_terminal_group(process_group);
    let pids = pids.to_vec();
    let _ = tokio::task::spawn_blocking(move || wait_terminal_group(process_group, pids)).await;
}

fn run_pty(
    spec: ProcessSpec,
    registry: Option<Arc<ProcessRegistry>>,
) -> Result<ProcessOutput, ProcessRunError> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(ProcessRunError::Spawn(
            "PTY mode requires an interactive terminal".to_owned(),
        ));
    }
    if spec.pipeline.stages.len() != 1 {
        return Err(ProcessRunError::Spawn(
            "PTY mode currently supports exactly one external command".to_owned(),
        ));
    }
    let StageCommand::External(invocation) = &spec.pipeline.stages[0].command else {
        return Err(ProcessRunError::Spawn(
            "PTY mode currently supports only external commands".to_owned(),
        ));
    };
    if spec.pipeline.stages[0].redirects != StageRedirects::default() {
        return Err(ProcessRunError::Spawn(
            "PTY mode does not support redirection".to_owned(),
        ));
    }

    let (columns, rows) = terminal::size().unwrap_or((80, 24));
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols: columns,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| ProcessRunError::Spawn(error.to_string()))?;
    let mut command = CommandBuilder::new(&invocation.executable);
    command.args(&invocation.arguments);
    command.cwd(&spec.cwd);
    if spec.inherit_environment {
        for (key, value) in std::env::vars() {
            command.env(key, value);
        }
    } else {
        command.env_clear();
    }
    for (key, value) in &spec.environment {
        command.env(key, value);
    }
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| ProcessRunError::Spawn(error.to_string()))?;
    let registered = RegisteredProcesses::new(registry, spec.request_id.clone());
    registered.register(
        child
            .process_id()
            .ok_or_else(|| ProcessRunError::Io("spawned PTY process has no id".to_owned()))?,
        &spec.session_id,
        &invocation.executable,
    );
    drop(pair.slave);
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| ProcessRunError::Io(error.to_string()))?;
    let mut writer = pair
        .master
        .take_writer()
        .map_err(|error| ProcessRunError::Io(error.to_string()))?;
    let output_thread = std::thread::spawn(move || {
        let mut stdout = std::io::stdout();
        let _ = std::io::copy(&mut reader, &mut stdout);
        let _ = stdout.flush();
    });

    terminal::enable_raw_mode().map_err(|error| ProcessRunError::Io(error.to_string()))?;
    let started = Instant::now();
    let timeout = Duration::from_millis(spec.timeout_ms);
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| ProcessRunError::Io(error.to_string()))?
        {
            break status;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            break child
                .wait()
                .map_err(|error| ProcessRunError::Io(error.to_string()))?;
        }
        if event::poll(Duration::from_millis(50))
            .map_err(|error| ProcessRunError::Io(error.to_string()))?
        {
            match event::read().map_err(|error| ProcessRunError::Io(error.to_string()))? {
                Event::Key(key)
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
                {
                    let bytes = encode_key(key.code, key.modifiers);
                    writer
                        .write_all(&bytes)
                        .map_err(|error| ProcessRunError::Io(error.to_string()))?;
                    writer
                        .flush()
                        .map_err(|error| ProcessRunError::Io(error.to_string()))?;
                }
                Event::Paste(text) => {
                    writer
                        .write_all(text.as_bytes())
                        .map_err(|error| ProcessRunError::Io(error.to_string()))?;
                    writer
                        .flush()
                        .map_err(|error| ProcessRunError::Io(error.to_string()))?;
                }
                Event::Resize(columns, rows) => {
                    let _ = pair.master.resize(PtySize {
                        rows,
                        cols: columns,
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
                _ => {}
            }
        }
    };
    let _ = terminal::disable_raw_mode();
    drop(writer);
    drop(pair.master);
    let _ = output_thread.join();

    let exit_code = if timed_out {
        124
    } else {
        u8::try_from(status.exit_code()).unwrap_or(255)
    };
    let failure = timed_out.then(|| {
        ExecutionFailure::new("timeout", "PTY command exceeded its timeout")
            .with_hint("increase --timeout-ms or exit the interactive program")
    });
    Ok(ProcessOutput {
        exit_code,
        stopped: false,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        failure,
        hint: None,
    })
}

struct RegisteredProcesses {
    registry: Option<Arc<ProcessRegistry>>,
    request_id: RequestId,
    keep_on_drop: bool,
}

impl RegisteredProcesses {
    fn new(registry: Option<Arc<ProcessRegistry>>, request_id: RequestId) -> Self {
        Self {
            registry,
            request_id,
            keep_on_drop: false,
        }
    }

    fn register(&self, pid: u32, session_id: &SessionId, executable: &str) {
        if let Some(registry) = &self.registry {
            registry.register(
                session_id.clone(),
                self.request_id.clone(),
                pid,
                executable.to_owned(),
            );
        }
    }

    fn register_grouped(
        &self,
        pid: u32,
        session_id: &SessionId,
        process_group: u32,
        executable: &str,
    ) {
        if let Some(registry) = &self.registry {
            registry.register_grouped(
                session_id.clone(),
                self.request_id.clone(),
                pid,
                process_group,
                executable.to_owned(),
            );
        }
    }

    fn keep(&mut self) {
        self.keep_on_drop = true;
    }
}

impl Drop for RegisteredProcesses {
    fn drop(&mut self) {
        if !self.keep_on_drop
            && let Some(registry) = &self.registry
        {
            registry.unregister_request(&self.request_id);
        }
    }
}

fn encode_key(code: KeyCode, modifiers: KeyModifiers) -> Vec<u8> {
    match code {
        KeyCode::Char(character) if modifiers.contains(KeyModifiers::CONTROL) => {
            let value = match character.to_ascii_lowercase() {
                'a'..='z' => character.to_ascii_lowercase() as u8 - b'a' + 1,
                ' ' => 0,
                '[' => 27,
                '\\' => 28,
                ']' => 29,
                '^' => 30,
                '_' => 31,
                _ => return Vec::new(),
            };
            vec![value]
        }
        KeyCode::Char(character) => character.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => b"\x1bOA".to_vec(),
        KeyCode::Down => b"\x1bOB".to_vec(),
        KeyCode::Right => b"\x1bOC".to_vec(),
        KeyCode::Left => b"\x1bOD".to_vec(),
        KeyCode::Home => b"\x1bOH".to_vec(),
        KeyCode::End => b"\x1bOF".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        _ => Vec::new(),
    }
}

fn open_input(
    cwd: &Path,
    workspace_root: Option<&Path>,
    path: &Path,
) -> Result<File, ProcessRunError> {
    let path = guard_read_path(cwd, workspace_root, path)?;
    File::open(&path).map_err(|error| {
        ProcessRunError::Redirection(format!(
            "failed to open stdin `{}`: {error}",
            path.display()
        ))
    })
}

fn prepare_stdio(
    cwd: &Path,
    workspace_root: Option<&Path>,
    redirects: &StageRedirects,
    previous_stdout: &mut Option<Stdio>,
) -> Result<PreparedStdio, ProcessRunError> {
    let stdin = if let Some(path) = &redirects.stdin {
        *previous_stdout = None;
        Stdio::from(open_input(cwd, workspace_root, path)?)
    } else if let Some(stdout) = previous_stdout.take() {
        stdout
    } else {
        Stdio::null()
    };
    if redirects.stderr_to_stdout {
        if let Some(redirect) = &redirects.stdout {
            let file = open_output(cwd, workspace_root, redirect)?;
            let stderr = file
                .try_clone()
                .map_err(|error| ProcessRunError::Io(error.to_string()))?;
            Ok(PreparedStdio {
                stdin,
                stdout: Stdio::from(file),
                stderr: Stdio::from(stderr),
                merged_stdout: None,
            })
        } else {
            let (reader, writer) =
                pipe().map_err(|error| ProcessRunError::Io(error.to_string()))?;
            let stderr = writer
                .try_clone()
                .map_err(|error| ProcessRunError::Io(error.to_string()))?;
            Ok(PreparedStdio {
                stdin,
                stdout: Stdio::from(writer),
                stderr: Stdio::from(stderr),
                merged_stdout: Some(reader),
            })
        }
    } else {
        let stdout = match &redirects.stdout {
            Some(redirect) => Stdio::from(open_output(cwd, workspace_root, redirect)?),
            None => Stdio::piped(),
        };
        let stderr = match &redirects.stderr {
            Some(redirect) => Stdio::from(open_output(cwd, workspace_root, redirect)?),
            None => Stdio::piped(),
        };
        Ok(PreparedStdio {
            stdin,
            stdout,
            stderr,
            merged_stdout: None,
        })
    }
}

struct PreparedStdio {
    stdin: Stdio,
    stdout: Stdio,
    stderr: Stdio,
    merged_stdout: Option<PipeReader>,
}

fn open_output(
    cwd: &Path,
    workspace_root: Option<&Path>,
    redirect: &FileRedirect,
) -> Result<File, ProcessRunError> {
    let path = guard_write_path(cwd, workspace_root, &redirect.path)?;
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    if redirect.append {
        options.append(true);
    } else {
        options.truncate(true);
    }
    options.open(&path).map_err(|error| {
        ProcessRunError::Redirection(format!(
            "failed to open stdout/stderr `{}`: {error}",
            path.display()
        ))
    })
}

fn resolve_path(cwd: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn guard_read_path(
    cwd: &Path,
    workspace_root: Option<&Path>,
    path: &Path,
) -> Result<PathBuf, ProcessRunError> {
    let candidate = resolve_path(cwd, path);
    let resolved = candidate.canonicalize().map_err(|error| {
        ProcessRunError::Redirection(format!(
            "failed to resolve input `{}`: {error}",
            candidate.display()
        ))
    })?;
    ensure_inside_workspace(workspace_root, &resolved)?;
    Ok(resolved)
}

fn guard_write_path(
    cwd: &Path,
    workspace_root: Option<&Path>,
    path: &Path,
) -> Result<PathBuf, ProcessRunError> {
    let candidate = resolve_path(cwd, path);
    let resolved = if candidate.exists() {
        candidate.canonicalize().map_err(|error| {
            ProcessRunError::Redirection(format!(
                "failed to resolve output `{}`: {error}",
                candidate.display()
            ))
        })?
    } else {
        let parent = candidate.parent().ok_or_else(|| {
            ProcessRunError::Redirection(format!(
                "output path `{}` has no parent",
                candidate.display()
            ))
        })?;
        let parent = parent.canonicalize().map_err(|error| {
            ProcessRunError::Redirection(format!(
                "failed to resolve output parent `{}`: {error}",
                parent.display()
            ))
        })?;
        parent.join(candidate.file_name().ok_or_else(|| {
            ProcessRunError::Redirection(format!(
                "output path `{}` has no file name",
                candidate.display()
            ))
        })?)
    };
    ensure_inside_workspace(workspace_root, &resolved)?;
    Ok(resolved)
}

fn ensure_inside_workspace(
    workspace_root: Option<&Path>,
    path: &Path,
) -> Result<(), ProcessRunError> {
    if workspace_root.is_some_and(|root| !path.starts_with(root)) {
        return Err(ProcessRunError::Redirection(format!(
            "`{}` is outside the managed workspace",
            path.display()
        )));
    }
    Ok(())
}

async fn join_stderr(
    tasks: Vec<JoinHandle<std::io::Result<OutputCapture>>>,
) -> Result<OutputCapture, ProcessRunError> {
    let mut combined = OutputCapture::empty();
    for task in tasks {
        let capture = task
            .await
            .map_err(|error| ProcessRunError::Io(error.to_string()))?
            .map_err(|error| ProcessRunError::Io(error.to_string()))?;
        combined.text.push_str(&capture.text);
        combined.bytes = combined.bytes.saturating_add(capture.bytes);
        combined.truncated |= capture.truncated;
    }
    Ok(combined)
}

fn abort_tasks(tasks: &mut Vec<JoinHandle<std::io::Result<OutputCapture>>>) {
    for task in tasks.drain(..) {
        task.abort();
    }
}

fn terminate_children(children: &mut [Child]) {
    for child in children.iter_mut() {
        terminate_process_tree(child);
    }
}

fn terminate_process_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        use nix::{
            sys::signal::{Signal, killpg},
            unistd::Pid,
        };

        if let Some(pid) = child.id().and_then(|pid| i32::try_from(pid).ok()) {
            let _ = killpg(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }

    let _ = child.start_kill();
}

async fn reap_children(children: &mut [Child]) -> Result<Vec<ExitStatus>, ProcessRunError> {
    let mut statuses = Vec::with_capacity(children.len());
    for child in children {
        statuses.push(
            child
                .wait()
                .await
                .map_err(|error| ProcessRunError::Io(error.to_string()))?,
        );
    }
    Ok(statuses)
}

fn normalized_exit_code(status: &ExitStatus) -> u8 {
    if let Some(code) = status.code() {
        return u8::try_from(code).unwrap_or((code.rem_euclid(256)) as u8);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        if let Some(signal) = status.signal() {
            return u8::try_from(128 + signal).unwrap_or(255);
        }
    }

    1
}

async fn capture_limited<R>(
    mut reader: R,
    limits: OutputLimits,
    artifact_dir: Option<PathBuf>,
    label: String,
) -> std::io::Result<OutputCapture>
where
    R: AsyncRead + Unpin,
{
    let mut head = Vec::with_capacity(limits.head_bytes.min(8192));
    let mut tail = VecDeque::with_capacity(limits.tail_bytes.min(8192));
    let mut total = 0_u64;
    let mut buffer = [0_u8; 8192];
    let mut artifact = ArtifactWriter::new(artifact_dir, &label)?;

    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        total += count as u64;
        artifact.write(&buffer[..count])?;
        append_bounded(
            &buffer[..count],
            limits.head_bytes,
            limits.tail_bytes,
            &mut head,
            &mut tail,
        );
    }

    let truncated = total > limits.max_bytes as u64;
    let mut bytes = head;
    if truncated {
        let omitted = total.saturating_sub(limits.max_bytes as u64);
        bytes.extend_from_slice(format!("\n...[osh truncated {omitted} bytes]...\n").as_bytes());
    }
    bytes.extend(tail);

    Ok(OutputCapture {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        bytes: total,
        truncated,
        artifact: artifact.finish(truncated, total)?,
    })
}

fn capture_limited_sync<R: Read>(
    mut reader: R,
    limits: OutputLimits,
    artifact_dir: Option<PathBuf>,
    label: String,
) -> std::io::Result<OutputCapture> {
    let mut head = Vec::with_capacity(limits.head_bytes.min(8192));
    let mut tail = VecDeque::with_capacity(limits.tail_bytes.min(8192));
    let mut total = 0_u64;
    let mut buffer = [0_u8; 8192];
    let mut artifact = ArtifactWriter::new(artifact_dir, &label)?;

    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        artifact.write(&buffer[..count])?;
        append_bounded(
            &buffer[..count],
            limits.head_bytes,
            limits.tail_bytes,
            &mut head,
            &mut tail,
        );
    }

    let truncated = total > limits.max_bytes as u64;
    let mut bytes = head;
    if truncated {
        let omitted = total.saturating_sub(limits.max_bytes as u64);
        bytes.extend_from_slice(format!("\n...[osh truncated {omitted} bytes]...\n").as_bytes());
    }
    bytes.extend(tail);
    Ok(OutputCapture {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        bytes: total,
        truncated,
        artifact: artifact.finish(truncated, total)?,
    })
}

struct ArtifactWriter {
    path: Option<PathBuf>,
    file: Option<File>,
    hasher: Sha256,
}

impl ArtifactWriter {
    fn new(directory: Option<PathBuf>, label: &str) -> std::io::Result<Self> {
        let Some(directory) = directory else {
            return Ok(Self {
                path: None,
                file: None,
                hasher: Sha256::new(),
            });
        };
        std::fs::create_dir_all(&directory)?;
        let sequence = ARTIFACT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = format!("{label}-{sequence}.out");
        let path = directory.join(file_name);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok(Self {
            path: Some(path),
            file: Some(file),
            hasher: Sha256::new(),
        })
    }

    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.hasher.update(bytes);
        if let Some(file) = &mut self.file {
            file.write_all(bytes)?;
        }
        Ok(())
    }

    fn finish(mut self, truncated: bool, total: u64) -> std::io::Result<Option<OutputArtifact>> {
        let Some(path) = self.path.take() else {
            return Ok(None);
        };
        if !truncated {
            drop(self.file.take());
            let _ = std::fs::remove_file(path);
            return Ok(None);
        }
        if let Some(mut file) = self.file.take() {
            file.flush()?;
            file.sync_all()?;
        }
        let expires_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            .saturating_add(24 * 60 * 60);
        Ok(Some(OutputArtifact {
            id: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("artifact")
                .to_owned(),
            bytes: total,
            sha256: encode_sha256(self.hasher.finalize()),
            expires_at,
        }))
    }
}

fn encode_sha256(digest: impl IntoIterator<Item = u8>) -> String {
    let digest = digest.into_iter().collect::<Vec<_>>();
    let mut encoded = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

fn append_bounded(
    input: &[u8],
    head_limit: usize,
    tail_limit: usize,
    head: &mut Vec<u8>,
    tail: &mut VecDeque<u8>,
) {
    let mut remaining = input;
    let head_remaining = head_limit.saturating_sub(head.len());
    if head_remaining > 0 {
        let count = remaining.len().min(head_remaining);
        head.extend_from_slice(&remaining[..count]);
        remaining = &remaining[count..];
    }

    for byte in remaining {
        if tail_limit == 0 {
            break;
        }
        if tail.len() == tail_limit {
            tail.pop_front();
        }
        tail.push_back(*byte);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use osh_protocol::OutputLimits;

    use super::capture_limited;

    #[tokio::test]
    async fn small_output_is_not_truncated() {
        let capture = capture_limited(
            Cursor::new(b"hello"),
            OutputLimits::from_max_bytes(64),
            None,
            "test".to_owned(),
        )
        .await
        .expect("capture");

        assert_eq!(capture.text, "hello");
        assert_eq!(capture.bytes, 5);
        assert!(!capture.truncated);
    }

    #[tokio::test]
    async fn large_output_keeps_head_and_tail() {
        let capture = capture_limited(
            Cursor::new(b"alpha-middle-omega"),
            OutputLimits {
                max_bytes: 10,
                head_bytes: 3,
                tail_bytes: 7,
            },
            None,
            "test".to_owned(),
        )
        .await
        .expect("capture");

        assert!(capture.truncated);
        assert!(capture.text.starts_with("alp"));
        assert!(
            capture.text.ends_with("e-omega"),
            "unexpected capture: {}",
            capture.text
        );
        assert_eq!(capture.bytes, 18);
    }

    #[tokio::test]
    async fn truncated_output_is_spilled_to_an_artifact() {
        let directory = std::env::temp_dir().join(format!(
            "osh-artifact-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).expect("artifact directory");
        let capture = capture_limited(
            Cursor::new(b"0123456789"),
            OutputLimits::from_max_bytes(4),
            Some(directory.clone()),
            "stdout".to_owned(),
        )
        .await
        .expect("capture");
        let artifact = capture.artifact.expect("artifact metadata");
        assert_eq!(
            std::fs::read(directory.join(&artifact.id)).expect("artifact contents"),
            b"0123456789"
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn cancellation_terminates_the_process_group() {
        use std::collections::BTreeMap;

        use osh_protocol::{
            Cancellation, CommandInvocation, CommandIoMode, CommandStage, Pipeline, ProcessRunner,
            ProcessSpec, RequestId, SessionId, StageCommand, StageRedirects,
        };
        use std::time::Duration;

        let cancellation = Cancellation::new();
        let runner = super::NativeProcessRunner::default();
        let task = runner.run(ProcessSpec {
            pipeline: Pipeline {
                stages: vec![CommandStage {
                    command: StageCommand::External(CommandInvocation::new(
                        "sleep",
                        vec!["5".to_owned()],
                    )),
                    redirects: StageRedirects::default(),
                }],
            },
            session_id: SessionId::new("test-session"),
            request_id: RequestId::new("test-request"),
            cwd: std::env::current_dir().expect("cwd"),
            environment: BTreeMap::new(),
            inherit_environment: true,
            stdin: None,
            workspace_root: None,
            artifact_dir: None,
            cancellation: cancellation.clone(),
            io_mode: CommandIoMode::Pipe,
            timeout_ms: 10_000,
            output_limit_bytes: 1024,
            terminal_foreground: false,
            kill_on_drop: true,
        });
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            cancellation.cancel();
        });

        let output = task.await.expect("cancelled process result");
        assert_eq!(output.exit_code, 130);
        assert_eq!(
            output.failure.expect("cancellation failure").code,
            "cancelled"
        );
    }
}
