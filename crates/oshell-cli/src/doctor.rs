use std::path::PathBuf;

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde::Serialize;

use crate::{build_info::BuildInfo, error::CliError};

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub ok: bool,
    pub build: BuildInfo,
    pub cwd: PathBuf,
    pub home: Option<PathBuf>,
    pub temp_dir: PathBuf,
    pub path: Option<String>,
    pub pty: Check,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub ok: bool,
    pub message: String,
}

pub fn run(json: bool) -> Result<(), CliError> {
    let cwd = std::env::current_dir().map_err(CliError::CurrentDirectory)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let temp_dir = std::env::temp_dir();
    let path = std::env::var("PATH").ok();
    let pty = check_pty();
    let report = DoctorReport {
        ok: cwd.is_dir()
            && home.as_ref().is_none_or(|path| path.is_dir())
            && temp_dir.is_dir()
            && path.is_some()
            && pty.ok,
        build: BuildInfo::current(),
        cwd,
        home,
        temp_dir,
        path,
        pty,
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(CliError::Json)?
        );
    } else {
        println!("{}", report.build);
        println!("cwd: {}", report.cwd.display());
        println!(
            "home: {}",
            report
                .home
                .as_ref()
                .map_or_else(|| "<unset>".to_owned(), |path| path.display().to_string())
        );
        println!("temp: {}", report.temp_dir.display());
        println!(
            "path: {}",
            if report.path.is_some() {
                "ok"
            } else {
                "missing"
            }
        );
        println!("pty: {}", report.pty.message);
        println!("status: {}", if report.ok { "ok" } else { "failed" });
    }
    Ok(())
}

fn check_pty() -> Check {
    let result: Result<bool, Box<dyn std::error::Error>> = (|| {
        let system = native_pty_system();
        let pair = system.openpty(PtySize::default())?;
        let mut command = CommandBuilder::new("/usr/bin/true");
        command.env_clear();
        let mut child = pair.slave.spawn_command(command)?;
        let status = child.wait()?;
        Ok(status.success())
    })();
    match result {
        Ok(true) => Check {
            ok: true,
            message: "ok".to_owned(),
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
