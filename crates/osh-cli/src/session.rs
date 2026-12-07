use std::path::Path;

use osh_engine::Session;
use osh_protocol::SessionPolicy;

use crate::{error::CliError, platform};

pub fn create_session(id: &str, cwd: &Path, policy: SessionPolicy) -> Result<Session, CliError> {
    let mut session = Session::with_policy(id, cwd, policy)?;
    if let Some(home) = std::env::var_os("HOME") {
        session.set_environment("HOME", home.to_string_lossy().into_owned());
    }
    session.set_environment(
        "PATH",
        platform::effective_path().to_string_lossy().into_owned(),
    );
    Ok(session)
}
