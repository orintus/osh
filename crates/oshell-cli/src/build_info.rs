use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct BuildInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub target: &'static str,
    pub profile: &'static str,
    pub commit: &'static str,
    pub build_id: &'static str,
    pub release_channel: &'static str,
}

impl BuildInfo {
    #[must_use]
    pub fn current() -> Self {
        Self {
            name: "oshell",
            version: env!("CARGO_PKG_VERSION"),
            target: option_env!("OSHELL_TARGET").unwrap_or("unknown"),
            profile: option_env!("OSHELL_BUILD_PROFILE").unwrap_or("unknown"),
            commit: option_env!("OSHELL_COMMIT_SHA").unwrap_or("unknown"),
            build_id: option_env!("OSHELL_BUILD_ID").unwrap_or("local"),
            release_channel: option_env!("OSHELL_RELEASE_CHANNEL").unwrap_or("dev"),
        }
    }
}

impl std::fmt::Display for BuildInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(formatter, "{} {}", self.name, self.version)?;
        writeln!(formatter, "channel: {}", self.release_channel)?;
        writeln!(formatter, "target: {}", self.target)?;
        writeln!(formatter, "profile: {}", self.profile)?;
        writeln!(formatter, "commit: {}", self.commit)?;
        write!(formatter, "build: {}", self.build_id)
    }
}
