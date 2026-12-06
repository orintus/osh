use std::sync::Arc;

use std::io::IsTerminal;

use osh_engine::Engine;
use osh_parser::parse_posix;
use osh_primitives::NativePrimitiveRunner;
use osh_protocol::{Capability, CommandIoMode, ExecutionRequest, ProcessController, SessionPolicy};
use osh_runtime::{NativeProcessRunner, ProcessRegistry, TerminalControl};

use crate::{
    build_info::BuildInfo,
    cli::{Action, Cli},
    config::ConfigOptions,
    doctor,
    error::CliError,
    output::write_result,
    profile::is_terminal_command,
    repl, script,
    serve::serve_stdio,
    session::create_session,
};

pub async fn run(cli: Cli) -> Result<u8, CliError> {
    if cli.version {
        println!("{}", BuildInfo::current());
        return Ok(0);
    }
    if cli.command.is_some() && cli.action.is_some() {
        return Err(CliError::ConflictingModes);
    }
    if cli.mcp && cli.action.is_some() {
        return Err(CliError::ConflictingModes);
    }
    let process_cwd = std::env::current_dir().map_err(CliError::CurrentDirectory)?;
    let session_cwd = cli.cwd.clone().unwrap_or(process_cwd);
    let policy = if cli.managed {
        let workspace_root = cli
            .workspace_root
            .clone()
            .ok_or(CliError::ManagedWorkspaceRootRequired)?;
        let mut capabilities = Vec::new();
        if cli.allow_read {
            capabilities.push(Capability::ReadWorkspace);
        }
        if cli.allow_write {
            capabilities.push(Capability::WriteWorkspace);
        }
        if cli.allow_exec {
            capabilities.push(Capability::ExecuteCommand);
        }
        SessionPolicy::managed(workspace_root, capabilities)
    } else {
        SessionPolicy::local()
    };
    if let Some(action) = cli.action {
        return match action {
            Action::Doctor => doctor::run(
                &doctor::DoctorSettings {
                    cwd: &session_cwd,
                    policy: &policy,
                    timeout_ms: cli.timeout_ms,
                    output_limit_bytes: cli.output_limit_bytes,
                    max_loop_iterations: cli.max_loop_iterations,
                    config: ConfigOptions {
                        disabled: cli.no_config,
                        explicit: cli.config.clone(),
                    },
                },
                cli.json,
            ),
            Action::Serve { stdio: true } => {
                serve_stdio(&session_cwd, policy, cli.max_concurrent_requests).await?;
                Ok(0)
            }
            Action::Serve { stdio: false } => Err(CliError::ServeRequiresStdio),
        };
    }

    if cli.mcp {
        let registry = std::sync::Arc::new(osh_runtime::ProcessRegistry::default());
        let engine = Engine::new(std::sync::Arc::new(NativeProcessRunner::with_registry(
            registry.clone(),
        )))
        .with_primitives(std::sync::Arc::new(NativePrimitiveRunner));
        let manager = osh_engine::SessionManager::new(engine, cli.max_concurrent_requests);
        let session_id = manager.create(&session_cwd, policy).await?;
        osh_mcp::run_stdio(manager, session_id, registry).await?;
        return Ok(0);
    }

    if let Some(path) = cli.script {
        if !cli.script_args.is_empty() {
            return Err(CliError::ScriptArgumentsUnsupported);
        }
        return script::run(
            &path,
            &session_cwd,
            policy,
            cli.timeout_ms,
            cli.output_limit_bytes,
            cli.max_loop_iterations,
            cli.json,
        )
        .await;
    }

    let Some(source) = cli.command else {
        let config = ConfigOptions {
            disabled: cli.no_config,
            explicit: cli.config,
        };
        return repl::run(
            &session_cwd,
            policy,
            cli.timeout_ms,
            cli.output_limit_bytes,
            cli.max_loop_iterations,
            config,
        )
        .await;
    };
    let mut session = create_session("local", &session_cwd, policy)?;
    session.set_max_loop_iterations(cli.max_loop_iterations);
    let registry = Arc::new(ProcessRegistry::default());
    let engine = Engine::new(Arc::new(NativeProcessRunner::with_registry(
        registry.clone(),
    )))
    .with_primitives(Arc::new(NativePrimitiveRunner));
    let terminal = !cli.json
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && parse_posix(&source).is_ok_and(|program| is_terminal_command(&program));
    let _terminal_control = terminal
        .then(TerminalControl::initialize)
        .transpose()
        .map_err(|error| CliError::Repl(error.to_string()))?;
    let mut request = ExecutionRequest::posix(source);
    request.timeout_ms = cli.timeout_ms;
    request.output_limit_bytes = cli.output_limit_bytes;
    request.io_mode = if terminal {
        CommandIoMode::Terminal
    } else {
        CommandIoMode::Pipe
    };
    let result = engine.execute(&mut session, &request).await;
    if result
        .failure
        .as_ref()
        .is_some_and(|failure| failure.code == "job_stopped")
    {
        for process in registry.list(session.id()) {
            let _ = registry.kill(session.id(), &process.handle, true).await;
        }
    }
    write_result(&result, cli.json)?;
    Ok(result.exit_code)
}
