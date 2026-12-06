use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use osh_protocol::{Capability, SecurityProfile, SessionPolicy};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::Serialize;

use crate::{build_info::BuildInfo, config::ConfigOptions, error::CliError, shell::ShellState};

pub struct DoctorSettings<'a> {
    pub cwd: &'a Path,
    pub policy: &'a SessionPolicy,
    pub timeout_ms: u64,
    pub output_limit_bytes: usize,
    pub max_loop_iterations: usize,
    pub config: ConfigOptions,
}

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub build: BuildInfo,
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub config: ConfigCheck,
    pub policy: PolicyCheck,
    pub path: Check,
    pub temp_dir: PathBuf,
    pub temp: Check,
    pub pty: Check,
    pub dependencies: Vec<DependencyCheck>,
    pub failure: Option<DoctorFailure>,
}

#[derive(Debug, Serialize)]
pub struct ConfigCheck {
    pub ok: bool,
    pub message: String,
    pub timeout_ms: u64,
    pub output_limit_bytes: usize,
    pub max_loop_iterations: usize,
    pub startup_files: String,
}

#[derive(Debug, Serialize)]
pub struct PolicyCheck {
    pub ok: bool,
    pub profile: &'static str,
    pub workspace_root: Option<PathBuf>,
    pub read_workspace: bool,
    pub write_workspace: bool,
    pub execute_command: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct DependencyCheck {
    pub name: &'static str,
    pub required: bool,
    pub ok: bool,
    pub path: Option<PathBuf>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct DoctorFailure {
    pub code: &'static str,
    pub hint: &'static str,
}

pub fn run(settings: &DoctorSettings<'_>, json: bool) -> Result<u8, CliError> {
    let home = env::var_os("HOME").map(PathBuf::from);
    let temp_dir = env::temp_dir();
    let config = check_config(settings);
    let policy = check_policy(settings.policy, settings.cwd);
    let path = check_path();
    let temp = check_temp_dir(&temp_dir);
    let pty = check_pty();
    let dependencies = ["cargo", "git", "less"]
        .into_iter()
        .map(check_dependency)
        .collect::<Vec<_>>();
    let ok = config.ok
        && policy.ok
        && path.ok
        && temp.ok
        && pty.ok
        && dependencies
            .iter()
            .all(|dependency| dependency.ok || !dependency.required);
    let failure = (!ok).then_some(DoctorFailure {
        code: "doctor_failed",
        hint: "fix every failed doctor check, then run `osh doctor` again",
    });
    let report = DoctorReport {
        ok,
        build: BuildInfo::current(),
        cwd: settings.cwd.to_path_buf(),
        home,
        config,
        policy,
        path,
        temp_dir,
        temp,
        pty,
        dependencies,
        failure,
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(CliError::Json)?
        );
    } else {
        print_human(&report);
    }

    Ok(u8::from(!report.ok))
}

fn print_human(report: &DoctorReport) {
    println!("{}", report.build);
    println!("cwd: {}", report.cwd.display());
    println!(
        "home: {}",
        report
            .home
            .as_ref()
            .map_or_else(|| "<unset>".to_owned(), |path| path.display().to_string())
    );
    println!(
        "config: {} ({})",
        check_label(report.config.ok),
        report.config.message
    );
    println!(
        "policy: {} ({})",
        check_label(report.policy.ok),
        report.policy.message
    );
    println!(
        "path: {} ({})",
        check_label(report.path.ok),
        report.path.message
    );
    println!(
        "temp: {} ({})",
        check_label(report.temp.ok),
        report.temp.message
    );
    println!(
        "pty: {} ({})",
        check_label(report.pty.ok),
        report.pty.message
    );
    for dependency in &report.dependencies {
        println!(
            "dependency {}: {} ({})",
            dependency.name,
            check_label(dependency.ok),
            dependency.message
        );
    }
    println!("status: {}", if report.ok { "ok" } else { "failed" });
    if let Some(failure) = &report.failure {
        println!("failure: {}", failure.code);
        println!("hint: {}", failure.hint);
    }
}

fn check_config(settings: &DoctorSettings<'_>) -> ConfigCheck {
    let mut ok = settings.cwd.is_dir()
        && settings.timeout_ms > 0
        && settings.output_limit_bytes > 0
        && settings.max_loop_iterations > 0;
    let startup_files = if settings.config.disabled {
        "disabled".to_owned()
    } else if let Some(path) = settings.config.resolve() {
        if path.is_file() {
            match fs::read_to_string(&path) {
                Ok(source) => {
                    for line in source.lines().map(str::trim) {
                        if line.is_empty() || line.starts_with('#') {
                            continue;
                        }
                        if ShellState::parse_directive(line).is_err() {
                            ok = false;
                            break;
                        }
                    }
                    path.display().to_string()
                }
                Err(_) => {
                    ok = false;
                    format!("{} (unreadable)", path.display())
                }
            }
        } else if settings.config.is_explicit() {
            ok = false;
            format!("{} (missing)", path.display())
        } else {
            "not present; using defaults".to_owned()
        }
    } else {
        "not present; using defaults".to_owned()
    };
    ConfigCheck {
        ok,
        message: if ok {
            "built-in defaults with CLI overrides".to_owned()
        } else {
            "cwd must exist and runtime limits must be greater than zero".to_owned()
        },
        timeout_ms: settings.timeout_ms,
        output_limit_bytes: settings.output_limit_bytes,
        max_loop_iterations: settings.max_loop_iterations,
        startup_files,
    }
}

fn check_policy(policy: &SessionPolicy, cwd: &Path) -> PolicyCheck {
    let profile = match policy.profile() {
        SecurityProfile::Local => "local",
        SecurityProfile::Managed => "managed",
    };
    let workspace_root = policy.workspace_root().map(Path::to_path_buf);
    let ok = match policy.profile() {
        SecurityProfile::Local => true,
        SecurityProfile::Managed => workspace_root.as_ref().is_some_and(|root| {
            root.is_dir()
                && cwd.is_dir()
                && cwd
                    .canonicalize()
                    .ok()
                    .zip(root.canonicalize().ok())
                    .is_some_and(|(cwd, root)| cwd.starts_with(root))
        }),
    };
    PolicyCheck {
        ok,
        profile,
        workspace_root,
        read_workspace: policy.allows(Capability::ReadWorkspace),
        write_workspace: policy.allows(Capability::WriteWorkspace),
        execute_command: policy.allows(Capability::ExecuteCommand),
        message: match (policy.profile(), ok) {
            (SecurityProfile::Local, _) => {
                "current user OS permissions; ExecuteCommand is not an OS sandbox".to_owned()
            }
            (SecurityProfile::Managed, true) => {
                "workspace boundary and capabilities validated".to_owned()
            }
            (SecurityProfile::Managed, false) => {
                "managed workspace root or cwd is invalid".to_owned()
            }
        },
    }
}

fn check_path() -> Check {
    let Some(path) = env::var_os("PATH") else {
        return Check {
            ok: false,
            message: "PATH is unset".to_owned(),
        };
    };
    let directories = env::split_paths(&path)
        .filter(|directory| directory.is_dir())
        .count();
    Check {
        ok: directories > 0,
        message: format!("{directories} usable directories"),
    }
}

fn check_temp_dir(temp_dir: &Path) -> Check {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let path = temp_dir.join(format!("osh-doctor-{}-{nonce}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(b"osh doctor\n")?;
        file.sync_all()?;
        drop(file);
        fs::remove_file(&path)
    })();
    match result {
        Ok(()) => Check {
            ok: true,
            message: "write and cleanup succeeded".to_owned(),
        },
        Err(error) => {
            let _ = fs::remove_file(&path);
            Check {
                ok: false,
                message: error.to_string(),
            }
        }
    }
}

fn check_pty() -> Check {
    let result: Result<bool, Box<dyn std::error::Error>> = (|| {
        let system = native_pty_system();
        let pair = system.openpty(PtySize::default())?;
        let mut command = CommandBuilder::new("/usr/bin/true");
        command.env_clear();
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let status = child.wait()?;
        drop(pair.master);
        Ok(status.success())
    })();
    match result {
        Ok(true) => Check {
            ok: true,
            message: "spawn and wait succeeded".to_owned(),
        },
        Ok(false) => Check {
            ok: false,
            message: "spawned but exited unsuccessfully".to_owned(),
        },
        Err(error) => Check {
            ok: false,
            message: error.to_string(),
        },
    }
}

fn check_dependency(name: &'static str) -> DependencyCheck {
    let path = find_executable(name);
    DependencyCheck {
        name,
        required: true,
        ok: path.is_some(),
        path: path.clone(),
        message: path.map_or_else(
            || "not found in PATH".to_owned(),
            |path| path.display().to_string(),
        ),
    }
}

fn find_executable(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|directory| directory.join(name))
        .find(|candidate| {
            candidate.is_file()
                && candidate
                    .metadata()
                    .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
        })
}

const fn check_label(ok: bool) -> &'static str {
    if ok { "ok" } else { "failed" }
}
