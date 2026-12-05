use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub statements: Vec<Statement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub pipeline: Pipeline,
    pub connector: Connector,
    pub background: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Connector {
    #[default]
    Always,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub stages: Vec<CommandStage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandStage {
    pub words: Vec<String>,
    pub redirects: StageRedirects,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageRedirects {
    pub stdin: Option<PathBuf>,
    pub stdin_data: Option<String>,
    pub stdout: Option<FileRedirect>,
    pub stderr: Option<FileRedirect>,
    pub stderr_to_stdout: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRedirect {
    pub path: PathBuf,
    pub append: bool,
}
