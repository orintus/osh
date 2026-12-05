use std::{
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use crossterm::{
    cursor::MoveTo,
    execute,
    terminal::{Clear, ClearType},
};
use osh_engine::Engine;
use osh_parser::{is_incomplete, parse_posix};
use osh_primitives::NativePrimitiveRunner;
use osh_protocol::{CommandIoMode, ExecutionRequest, SessionPolicy};
use osh_runtime::NativeProcessRunner;
use rustyline::{
    Config, Editor, config::CompletionType, error::ReadlineError, history::FileHistory,
};

use crate::{
    build_info::BuildInfo,
    error::CliError,
    output::write_result,
    profile::is_terminal_command,
    session::create_session,
    tty::{TtyHelper, color_enabled, prompt as render_prompt},
};

pub async fn run(
    cwd: &Path,
    policy: SessionPolicy,
    timeout_ms: u64,
    output_limit_bytes: usize,
    max_loop_iterations: usize,
) -> Result<u8, CliError> {
    let mut session = create_session("repl", cwd, policy)?;
    session.set_max_loop_iterations(max_loop_iterations);
    print_startup(session.cwd(), session.policy());
    let engine = Engine::new(Arc::new(NativeProcessRunner::default()))
        .with_primitives(Arc::new(NativePrimitiveRunner));
    let history_path = history_path()?;
    if let Some(parent) = history_path.parent() {
        std::fs::create_dir_all(parent).map_err(CliError::Output)?;
    }
    let config = Config::builder()
        .completion_type(CompletionType::List)
        .build();
    let mut editor = Editor::<TtyHelper, FileHistory>::with_config(config)
        .map_err(|error| CliError::Repl(error.to_string()))?;
    let color = std::io::stdout().is_terminal() && color_enabled();
    editor.set_helper(Some(TtyHelper::from_session(&session, color)));
    let _ = editor.load_history(&history_path);
    let mut source = String::new();
    let mut last_exit = 0_u8;

    loop {
        if let Some(helper) = editor.helper_mut() {
            helper.update_context(&session);
        }
        let prompt = render_prompt(session.cwd(), last_exit, color);
        let line = match editor.readline(&prompt) {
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
        let parsed = parse_posix(&source);
        if let Err(error) = &parsed
            && is_incomplete(error)
        {
            continue;
        }
        let terminal_command = parsed.as_ref().is_ok_and(is_terminal_command);
        let mut request = ExecutionRequest::posix(source.clone());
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
        let cancellation = request.cancellation.clone();
        let execution = engine.execute(&mut session, &request);
        tokio::pin!(execution);
        let result = tokio::select! {
            result = &mut execution => result,
            _ = tokio::signal::ctrl_c() => {
                cancellation.cancel();
                execution.await
            }
        };
        last_exit = result.exit_code;
        write_result(&result, false)?;
        source.clear();
    }
    let _ = editor.save_history(&history_path);
    Ok(last_exit)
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
