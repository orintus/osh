use std::{
    fs,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::Arc,
};

use crossterm::{
    cursor::MoveTo,
    execute,
    terminal::{Clear, ClearType},
};
use osh_engine::{Engine, Session};
use osh_parser::{is_incomplete, parse_posix};
use osh_primitives::NativePrimitiveRunner;
use osh_protocol::{
    CommandIoMode, ExecutionRequest, ExecutionResult, ProcessSignal, SessionPolicy,
};
use osh_runtime::{NativeProcessRunner, ProcessRegistry, TerminalControl};
use osh_shell::{
    JobId, JobInfo, JobManager, JobSpec, JobState, JobTransition, ProgramSegment,
    is_stopped_result, split_program,
};
use rustyline::{
    Cmd, ConditionalEventHandler, Config, Editor, Event, EventContext, EventHandler, KeyCode,
    KeyEvent, Modifiers, RepeatCount, config::CompletionType, error::ReadlineError,
    history::FileHistory,
};

use crate::{
    build_info::BuildInfo,
    config::ConfigOptions,
    error::CliError,
    output::write_result,
    profile::is_terminal_command,
    session::create_session,
    shell::{ShellDirective, ShellState},
    terminal_integration,
    tty::{TtyHelper, color_enabled, prompt as render_prompt},
};

#[derive(Clone, Copy)]
struct ReplSettings {
    timeout_ms: u64,
    output_limit_bytes: usize,
    color: bool,
}

pub async fn run(
    cwd: &Path,
    policy: SessionPolicy,
    timeout_ms: u64,
    output_limit_bytes: usize,
    max_loop_iterations: usize,
    config: ConfigOptions,
) -> Result<u8, CliError> {
    let mut session = create_session("repl", cwd, policy)?;
    session.set_max_loop_iterations(max_loop_iterations);
    let terminal_control = TerminalControl::initialize().ok();
    print_startup(session.cwd(), session.policy());
    let registry = Arc::new(ProcessRegistry::default());
    let engine = Engine::new(Arc::new(NativeProcessRunner::with_registry(
        registry.clone(),
    )))
    .with_primitives(Arc::new(NativePrimitiveRunner));
    let jobs = JobManager::with_process_controller(registry);
    let mut shell = ShellState::default();
    if let Some(config_path) = config.resolve() {
        if config_path.is_file() {
            load_config_file(
                &config_path,
                &engine,
                &mut session,
                &mut shell,
                max_loop_iterations,
                0,
            )
            .await?;
        } else if config.is_explicit() {
            return Err(CliError::Input(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("configuration file not found: {}", config_path.display()),
            )));
        }
    }
    let history_path = history_path()?;
    if let Some(parent) = history_path.parent() {
        std::fs::create_dir_all(parent).map_err(CliError::Output)?;
    }
    let config = Config::builder()
        .completion_type(CompletionType::List)
        .build();
    let mut editor = Editor::<TtyHelper, FileHistory>::with_config(config)
        .map_err(|error| CliError::Repl(error.to_string()))?;
    editor.bind_sequence(
        Event::from(KeyEvent(KeyCode::Tab, Modifiers::NONE)),
        EventHandler::Conditional(Box::new(TabHintHandler)),
    );
    let color = std::io::stdout().is_terminal() && color_enabled();
    let settings = ReplSettings {
        timeout_ms,
        output_limit_bytes,
        color,
    };
    editor.set_helper(Some(TtyHelper::from_session(&session, color, &shell)));
    let _ = editor.load_history(&history_path);
    let history_entries = editor.history().iter().cloned().collect::<Vec<_>>();
    if let Some(helper) = editor.helper_mut() {
        helper.replace_history(history_entries);
    }
    let mut source = String::new();
    let mut last_exit = 0_u8;
    let mut command_running = false;

    loop {
        if command_running {
            terminal_integration::command_finished(last_exit).map_err(CliError::Output)?;
            command_running = false;
        }
        if let Some(helper) = editor.helper_mut() {
            helper.update_context(&session, &shell);
        }
        let prompt_template = shell
            .prompt_template()
            .or_else(|| session.environment().get("OSH_PROMPT").map(String::as_str));
        let raw_prompt = render_prompt(session.cwd(), last_exit, false, prompt_template);
        let styled_prompt = terminal_integration::prompt(render_prompt(
            session.cwd(),
            last_exit,
            color,
            prompt_template,
        ));
        let line = match editor.readline(&(raw_prompt, styled_prompt)) {
            Ok(line) => line,
            Err(ReadlineError::Interrupted) => {
                source.clear();
                continue;
            }
            Err(ReadlineError::Eof) => break,
            Err(error) => return Err(CliError::Repl(error.to_string())),
        };
        if source.is_empty() && matches!(line.trim(), "exit" | "quit") {
            break;
        }
        if source.is_empty() && line.trim() == "clear" {
            execute!(std::io::stdout(), Clear(ClearType::All), MoveTo(0, 0))
                .map_err(CliError::Output)?;
            std::io::stdout().flush().map_err(CliError::Output)?;
            source.clear();
            continue;
        }
        if !source.is_empty() {
            source.push('\n');
        }
        source.push_str(&line);
        if source.trim().is_empty() {
            source.clear();
            continue;
        }
        let _ = editor.add_history_entry(line.as_str());
        if let Some(helper) = editor.helper_mut() {
            helper.append_history(line.clone());
        }
        let parsed_original = parse_posix(&source);
        if let Err(error) = &parsed_original
            && is_incomplete(error)
        {
            continue;
        }
        terminal_integration::command_started().map_err(CliError::Output)?;
        command_running = true;
        match ShellState::parse_directive(source.trim()) {
            Ok(Some(directive)) => {
                match &directive {
                    ShellDirective::Source(path) => {
                        match resolve_source_path(path, session.cwd()) {
                            Ok(path) => {
                                if let Err(error) = load_config_file(
                                    &path,
                                    &engine,
                                    &mut session,
                                    &mut shell,
                                    max_loop_iterations,
                                    0,
                                )
                                .await
                                {
                                    eprintln!("osh: {error}");
                                    last_exit = 1;
                                } else {
                                    last_exit = 0;
                                }
                            }
                            Err(error) => {
                                eprintln!("osh: {error}");
                                last_exit = 1;
                            }
                        }
                    }
                    _ => {
                        shell.apply(directive);
                        last_exit = 0;
                    }
                }
                source.clear();
                continue;
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("osh: config: {error}");
                last_exit = 2;
                source.clear();
                continue;
            }
        }
        let expanded_source = shell.expand_interactive(source.trim());
        if let Some(exit_code) =
            run_job_builtin(&jobs, terminal_control.as_ref(), expanded_source.trim()).await?
        {
            last_exit = exit_code;
            source.clear();
            continue;
        }
        let parsed = parse_posix(&expanded_source);
        if let Err(error) = &parsed
            && is_incomplete(error)
        {
            continue;
        }
        if let Ok(Some(program)) = engine.parse_posix_program(&session, &expanded_source) {
            let segments = split_program(program);
            if ProgramSegment::has_background(&segments) {
                last_exit = run_program_segments(
                    &engine,
                    &jobs,
                    &mut session,
                    &expanded_source,
                    segments,
                    settings,
                )
                .await?;
                source.clear();
                continue;
            }
        }
        let terminal_command = parsed.as_ref().is_ok_and(is_terminal_command);
        let mut request = ExecutionRequest::posix(expanded_source.clone());
        request.timeout_ms = timeout_ms;
        request.output_limit_bytes = output_limit_bytes;
        request.io_mode = if terminal_command {
            CommandIoMode::Terminal
        } else {
            CommandIoMode::Pipe
        };
        if terminal_command && color {
            request
                .environment
                .insert("CLICOLOR".to_owned(), "1".to_owned());
        }
        let request_id = request.request_id.clone();
        let cancellation = request.cancellation.clone();
        let result = execute_request(&engine, &mut session, request).await;
        last_exit = result.exit_code;
        if is_stopped_result(&result) {
            let job_id = jobs.adopt_stopped(JobSpec {
                command: expanded_source.trim().to_owned(),
                session_id: session.id().clone(),
                request_id,
                cancellation,
                cwd: session.cwd().to_path_buf(),
                interactive: true,
            });
            println!("[{job_id}] Stopped  {}", expanded_source.trim());
        } else {
            write_result(&result, false)?;
        }
        source.clear();
    }
    jobs.shutdown().await;
    let _ = editor.save_history(&history_path);
    Ok(last_exit)
}

struct TabHintHandler;

impl ConditionalEventHandler for TabHintHandler {
    fn handle(
        &self,
        _event: &Event,
        _repeat: RepeatCount,
        _positive: bool,
        context: &EventContext,
    ) -> Option<Cmd> {
        context.has_hint().then_some(Cmd::CompleteHint)
    }
}

async fn load_config_file(
    path: &Path,
    engine: &Engine,
    session: &mut Session,
    shell: &mut ShellState,
    max_loop_iterations: usize,
    depth: usize,
) -> Result<(), CliError> {
    if depth >= 16 {
        return Err(CliError::Repl(format!(
            "configuration source nesting exceeded at {}",
            path.display()
        )));
    }
    let source = fs::read_to_string(path).map_err(CliError::Input)?;
    let mut failures = 0;
    for (line_number, line) in source.lines().enumerate() {
        let command = line.trim();
        if command.is_empty() || command.starts_with('#') {
            continue;
        }
        match ShellState::parse_directive(command) {
            Ok(Some(ShellDirective::Source(source_path))) => {
                match resolve_source_path(&source_path, session.cwd()) {
                    Ok(source_path) => {
                        if let Err(error) = Box::pin(load_config_file(
                            &source_path,
                            engine,
                            session,
                            shell,
                            max_loop_iterations,
                            depth + 1,
                        ))
                        .await
                        {
                            failures += 1;
                            eprintln!(
                                "osh: config {}:{}: {error}",
                                path.display(),
                                line_number + 1
                            );
                        }
                    }
                    Err(error) => {
                        failures += 1;
                        eprintln!(
                            "osh: config {}:{}: {error}",
                            path.display(),
                            line_number + 1
                        );
                    }
                }
            }
            Ok(Some(directive)) => shell.apply(directive),
            Ok(None) => {
                let expanded = shell.expand_aliases(command);
                let mut request = ExecutionRequest::posix(expanded);
                request.timeout_ms = 60_000;
                request.output_limit_bytes = 64 * 1024;
                request.io_mode = CommandIoMode::Pipe;
                let result = engine.execute(session, &request).await;
                if !result.ok {
                    failures += 1;
                    let message = result.failure.as_ref().map_or_else(
                        || format!("exit {}", result.exit_code),
                        |failure| format!("{}: {}", failure.code, failure.message),
                    );
                    eprintln!(
                        "osh: config {}:{}: {message}",
                        path.display(),
                        line_number + 1
                    );
                }
            }
            Err(error) => {
                failures += 1;
                eprintln!(
                    "osh: config {}:{}: {error}",
                    path.display(),
                    line_number + 1
                );
            }
        }
        session.set_max_loop_iterations(max_loop_iterations);
    }
    if failures > 0 {
        shell
            .config_errors
            .push(format!("{}: {failures} error(s)", path.display()));
    }
    Ok(())
}

fn resolve_source_path(source: &str, cwd: &Path) -> Result<PathBuf, CliError> {
    let expanded = if source == "~" {
        std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            CliError::Repl("HOME is unavailable for source path expansion".to_owned())
        })?
    } else if let Some(rest) = source.strip_prefix("~/") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| {
                CliError::Repl("HOME is unavailable for source path expansion".to_owned())
            })?
            .join(rest)
    } else {
        PathBuf::from(source)
    };
    Ok(if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    })
}

async fn execute_request(
    engine: &Engine,
    session: &mut Session,
    request: ExecutionRequest,
) -> ExecutionResult {
    let cancellation = request.cancellation.clone();
    let execution = engine.execute(session, &request);
    tokio::pin!(execution);
    tokio::select! {
        result = &mut execution => result,
        _ = tokio::signal::ctrl_c() => {
            cancellation.cancel();
            execution.await
        }
    }
}

async fn run_program_segments(
    engine: &Engine,
    jobs: &JobManager,
    session: &mut Session,
    source: &str,
    segments: Vec<ProgramSegment>,
    settings: ReplSettings,
) -> Result<u8, CliError> {
    let mut last_exit = 0;
    for segment in segments {
        if segment.background {
            let mut job_session = session.clone();
            let job_engine = engine.clone();
            let mut request = ExecutionRequest::posix(source.to_owned());
            request.timeout_ms = settings.timeout_ms;
            request.output_limit_bytes = settings.output_limit_bytes;
            let terminal_command = is_terminal_command(&segment.program);
            request.io_mode = if terminal_command {
                CommandIoMode::Terminal
            } else {
                CommandIoMode::Pipe
            };
            request.terminal_foreground = false;
            request.kill_on_drop = false;
            let request_id = request.request_id.clone();
            let cancellation = request.cancellation.clone();
            let job_id = jobs.spawn(
                JobSpec {
                    command: source.trim().to_owned(),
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
            println!("[{job_id}] started");
            last_exit = 0;
            continue;
        }

        let terminal_command = is_terminal_command(&segment.program);
        let mut request = ExecutionRequest::posix(source.to_owned());
        request.timeout_ms = settings.timeout_ms;
        request.output_limit_bytes = settings.output_limit_bytes;
        request.io_mode = if terminal_command {
            CommandIoMode::Terminal
        } else {
            CommandIoMode::Pipe
        };
        if terminal_command && settings.color {
            request
                .environment
                .insert("CLICOLOR".to_owned(), "1".to_owned());
        }
        let request_id = request.request_id.clone();
        let cancellation = request.cancellation.clone();
        let result = execute_request(engine, session, request).await;
        last_exit = result.exit_code;
        if is_stopped_result(&result) {
            let job_id = jobs.adopt_stopped(JobSpec {
                command: source.trim().to_owned(),
                session_id: session.id().clone(),
                request_id,
                cancellation,
                cwd: session.cwd().to_path_buf(),
                interactive: true,
            });
            println!("[{job_id}] Stopped  {}", source.trim());
        } else {
            write_result(&result, false)?;
        }
    }
    Ok(last_exit)
}

pub(crate) async fn run_job_builtin(
    jobs: &JobManager,
    terminal_control: Option<&TerminalControl>,
    source: &str,
) -> Result<Option<u8>, CliError> {
    let arguments = source.split_whitespace().collect::<Vec<_>>();
    match arguments.as_slice() {
        ["jobs"] => {
            for job in jobs.list() {
                let state = match (job.state, job.exit_code) {
                    (JobState::Running, _) => "Running".to_owned(),
                    (JobState::Stopped, _) => "Stopped".to_owned(),
                    (JobState::Done, Some(exit_code)) => format!("Done ({exit_code})"),
                    (JobState::Done, None) => "Done".to_owned(),
                };
                let pid = job
                    .pid
                    .map_or_else(String::new, |pid| format!(" pid {pid}"));
                println!("[{}] {state}{pid}  {}", job.id, job.command);
            }
            Ok(Some(0))
        }
        ["wait"] => {
            let results = jobs.wait_all().await;
            let mut exit_code = 0;
            for (job_id, result) in results {
                println!("[{job_id}] exit {}", result.exit_code);
                exit_code = result.exit_code;
                write_result(&result, false)?;
            }
            Ok(Some(exit_code))
        }
        ["wait", specifier] => {
            let Some(id) = parse_job_id(specifier) else {
                return Ok(Some(1));
            };
            match jobs.wait(id).await {
                Ok(result) => {
                    let exit_code = result.exit_code;
                    println!("[{id}] exit {exit_code}");
                    write_result(&result, false)?;
                    Ok(Some(exit_code))
                }
                Err(error) => {
                    eprintln!("osh: {error}");
                    Ok(Some(1))
                }
            }
        }
        ["disown"] => {
            for job in jobs.list() {
                let _ = jobs.disown(job.id).await;
            }
            Ok(Some(0))
        }
        ["disown", specifier] => {
            let Some(id) = parse_job_id(specifier) else {
                return Ok(Some(1));
            };
            match jobs.disown(id).await {
                Ok(_) => {
                    println!("[{id}] disowned");
                    Ok(Some(0))
                }
                Err(error) => {
                    eprintln!("osh: {error}");
                    Ok(Some(1))
                }
            }
        }
        ["fg"] => foreground_latest_job(jobs, terminal_control).await,
        ["fg", specifier] => {
            let Some(id) = parse_job_id(specifier) else {
                return Ok(Some(1));
            };
            foreground_job(jobs, terminal_control, id).await
        }
        ["bg"] => background_latest_job(jobs).await,
        ["bg", specifier] => {
            let Some(id) = parse_job_id(specifier) else {
                return Ok(Some(1));
            };
            background_job(jobs, id).await
        }
        ["kill", specifier] if specifier.starts_with('%') => {
            let Some(id) = parse_job_id(specifier) else {
                return Ok(Some(1));
            };
            signal_job(jobs, id, ProcessSignal::Terminate).await
        }
        ["kill", signal, specifier] => {
            let signal = match signal.parse::<ProcessSignal>() {
                Ok(signal) => signal,
                Err(error) => {
                    eprintln!("osh: {error}");
                    return Ok(Some(1));
                }
            };
            let Some(id) = parse_job_id(specifier) else {
                return Ok(Some(1));
            };
            signal_job(jobs, id, signal).await
        }
        _ => Ok(None),
    }
}

async fn signal_job(
    jobs: &JobManager,
    id: JobId,
    signal: ProcessSignal,
) -> Result<Option<u8>, CliError> {
    match jobs.signal(id, signal).await {
        Ok(result) => {
            println!("[{id}] sent {}", result.signal);
            Ok(Some(0))
        }
        Err(error) => {
            eprintln!("osh: {error}");
            Ok(Some(1))
        }
    }
}

async fn foreground_latest_job(
    jobs: &JobManager,
    terminal_control: Option<&TerminalControl>,
) -> Result<Option<u8>, CliError> {
    let Some(info) = latest_job(jobs, |job| {
        matches!(job.state, JobState::Stopped | JobState::Running)
    }) else {
        eprintln!("osh: no current job");
        return Ok(Some(1));
    };
    foreground_job(jobs, terminal_control, info.id).await
}

async fn foreground_job(
    jobs: &JobManager,
    terminal_control: Option<&TerminalControl>,
    id: JobId,
) -> Result<Option<u8>, CliError> {
    let info = match jobs.inspect(id) {
        Ok(info) => info,
        Err(error) => {
            eprintln!("osh: {error}");
            return Ok(Some(1));
        }
    };
    if info.state == JobState::Done {
        println!("[{id}] exit {}", info.exit_code.unwrap_or(1));
        return Ok(Some(info.exit_code.unwrap_or(1)));
    }
    if !info.interactive {
        eprintln!("osh: job `{id}` is not attached to a terminal");
        return Ok(Some(1));
    }
    let Some(process_group) = info.process_group else {
        eprintln!("osh: job `{id}` has no process group");
        return Ok(Some(1));
    };
    let Some(control) = terminal_control else {
        eprintln!("osh: terminal job control is unavailable");
        return Ok(Some(1));
    };
    let _foreground = match (*control).foreground(process_group) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("osh: {error}");
            return Ok(Some(1));
        }
    };
    if info.state == JobState::Stopped
        && let Err(error) = jobs.resume(id).await
    {
        eprintln!("osh: {error}");
        return Ok(Some(1));
    }
    match jobs.wait_transition(id).await {
        Ok(JobTransition::Finished(result)) => {
            let exit_code = result.exit_code;
            write_result(&result, false)?;
            Ok(Some(exit_code))
        }
        Ok(JobTransition::Stopped) => {
            println!("[{id}] Stopped  {}", info.command);
            Ok(Some(148))
        }
        Err(error) => {
            eprintln!("osh: {error}");
            Ok(Some(1))
        }
    }
}

async fn background_latest_job(jobs: &JobManager) -> Result<Option<u8>, CliError> {
    let Some(info) = latest_job(jobs, |job| job.state == JobState::Stopped) else {
        eprintln!("osh: no stopped job");
        return Ok(Some(1));
    };
    background_job(jobs, info.id).await
}

async fn background_job(jobs: &JobManager, id: JobId) -> Result<Option<u8>, CliError> {
    let info = match jobs.inspect(id) {
        Ok(info) => info,
        Err(error) => {
            eprintln!("osh: {error}");
            return Ok(Some(1));
        }
    };
    match info.state {
        JobState::Done => {
            eprintln!("osh: job `{id}` has already finished");
            Ok(Some(1))
        }
        JobState::Running => {
            println!("[{id}] already running");
            Ok(Some(0))
        }
        JobState::Stopped => match jobs.resume(id).await {
            Ok(()) => {
                println!("[{id}] continued  {}", info.command);
                Ok(Some(0))
            }
            Err(error) => {
                eprintln!("osh: {error}");
                Ok(Some(1))
            }
        },
    }
}

fn latest_job(jobs: &JobManager, predicate: impl Fn(&JobInfo) -> bool) -> Option<JobInfo> {
    jobs.list()
        .into_iter()
        .filter(predicate)
        .max_by_key(|job| (job.started_at_ms, job.id))
}

fn parse_job_id(specifier: &str) -> Option<JobId> {
    match JobId::from_str(specifier) {
        Ok(id) => Some(id),
        Err(error) => {
            eprintln!("osh: {error}");
            None
        }
    }
}

fn print_startup(cwd: &Path, policy: &SessionPolicy) {
    let profile = match policy.profile() {
        osh_protocol::SecurityProfile::Local => "local",
        osh_protocol::SecurityProfile::Managed => "managed",
    };
    let workspace = policy
        .workspace_root()
        .map_or_else(|| "<none>".to_owned(), |path| path.display().to_string());
    println!("Osh {} (early alpha)", BuildInfo::current().version);
    println!("profile: {profile}");
    println!("cwd: {}", cwd.display());
    println!("workspace: {workspace}");
    println!(
        "known limitations: incomplete Bash compatibility; managed execution is not an OS sandbox; Windows is unsupported"
    );
    println!("diagnostics: run `osh doctor`; see docs/trial/known-limitations.md");
    println!();
}

fn history_path() -> Result<PathBuf, CliError> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|path| path.join("osh"));

    base.map(|path| path.join("history"))
        .ok_or_else(|| CliError::Repl("unable to determine history directory".to_owned()))
}
