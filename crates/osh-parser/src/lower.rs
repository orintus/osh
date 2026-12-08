use osh_protocol::{
    CommandInvocation, CommandStage, Connector, FileRedirect, Pipeline, Program, SessionOperation,
    StageCommand, StageRedirects, Statement,
};

use crate::{ParseError, ast};

pub fn lower_program(program: ast::Program) -> Result<Program, ParseError> {
    let mut statements = Vec::with_capacity(program.statements.len());
    for statement in program.statements {
        statements.push(Statement {
            pipeline: lower_pipeline_pipeline(statement.pipeline)?,
            connector: match statement.connector {
                ast::Connector::Always => Connector::Always,
                ast::Connector::And => Connector::And,
                ast::Connector::Or => Connector::Or,
            },
            background: statement.background,
        });
    }
    Ok(Program::statements(statements))
}

fn lower_pipeline_pipeline(pipeline: ast::Pipeline) -> Result<Pipeline, ParseError> {
    if pipeline.stages.is_empty() {
        return Err(ParseError::EmptyCommand);
    }
    let mut stages = Vec::with_capacity(pipeline.stages.len());
    for stage in pipeline.stages {
        let mut words = stage.words.into_iter();
        let executable = words.next().ok_or(ParseError::EmptyCommand)?;
        if executable.is_empty() {
            return Err(ParseError::EmptyCommandName);
        }
        stages.push(CommandStage {
            command: lower_command(executable, words.collect())?,
            redirects: StageRedirects {
                stdin: stage.redirects.stdin,
                stdin_data: stage.redirects.stdin_data,
                stdout: stage.redirects.stdout.map(FileRedirect::from),
                stderr: stage.redirects.stderr.map(FileRedirect::from),
                stderr_to_stdout: stage.redirects.stderr_to_stdout,
            },
        });
    }
    Ok(Pipeline { stages })
}

fn lower_command(executable: String, arguments: Vec<String>) -> Result<StageCommand, ParseError> {
    match executable.as_str() {
        "pwd" if arguments.is_empty() => Ok(StageCommand::Builtin(SessionOperation::Pwd)),
        "pwd" => Err(ParseError::InvalidBuiltin {
            name: "pwd",
            usage: "pwd",
        }),
        "cd" if arguments.len() <= 1 => Ok(StageCommand::Builtin(SessionOperation::Cd {
            path: arguments.into_iter().next().map(Into::into),
        })),
        "cd" => Err(ParseError::InvalidBuiltin {
            name: "cd",
            usage: "cd [PATH]",
        }),
        "export" if arguments.len() == 1 => {
            let argument = arguments
                .into_iter()
                .next()
                .ok_or(ParseError::InvalidBuiltin {
                    name: "export",
                    usage: "export NAME=VALUE",
                })?;
            let (key, value) = argument.split_once('=').ok_or(ParseError::InvalidBuiltin {
                name: "export",
                usage: "export NAME=VALUE",
            })?;
            if key.is_empty() {
                return Err(ParseError::InvalidBuiltin {
                    name: "export",
                    usage: "export NAME=VALUE",
                });
            }
            Ok(StageCommand::Builtin(SessionOperation::Export {
                key: key.to_owned(),
                value: value.to_owned(),
            }))
        }
        "export" => Err(ParseError::InvalidBuiltin {
            name: "export",
            usage: "export NAME=VALUE",
        }),
        "unset" if arguments.len() == 1 => {
            let key = arguments
                .into_iter()
                .next()
                .ok_or(ParseError::InvalidBuiltin {
                    name: "unset",
                    usage: "unset NAME",
                })?;
            if key.is_empty() || key.contains('=') {
                return Err(ParseError::InvalidBuiltin {
                    name: "unset",
                    usage: "unset NAME",
                });
            }
            Ok(StageCommand::Builtin(SessionOperation::Unset { key }))
        }
        "unset" => Err(ParseError::InvalidBuiltin {
            name: "unset",
            usage: "unset NAME",
        }),
        "tx.begin" if arguments.is_empty() => Ok(StageCommand::Builtin(SessionOperation::TxBegin)),
        "tx.commit" if arguments.is_empty() => {
            Ok(StageCommand::Builtin(SessionOperation::TxCommit))
        }
        "tx.preview" if arguments.is_empty() => {
            Ok(StageCommand::Builtin(SessionOperation::TxPreview {
                max_bytes: None,
            }))
        }
        "tx.rollback" if arguments.is_empty() => {
            Ok(StageCommand::Builtin(SessionOperation::TxRollback))
        }
        "tx.begin" => Err(ParseError::InvalidBuiltin {
            name: "tx.begin",
            usage: "tx.begin",
        }),
        "tx.commit" => Err(ParseError::InvalidBuiltin {
            name: "tx.commit",
            usage: "tx.commit",
        }),
        "tx.preview" => Err(ParseError::InvalidBuiltin {
            name: "tx.preview",
            usage: "tx.preview",
        }),
        "tx.rollback" => Err(ParseError::InvalidBuiltin {
            name: "tx.rollback",
            usage: "tx.rollback",
        }),
        _ => Ok(StageCommand::External(CommandInvocation::new(
            executable, arguments,
        ))),
    }
}

impl From<ast::FileRedirect> for FileRedirect {
    fn from(value: ast::FileRedirect) -> Self {
        Self {
            path: value.path,
            append: value.append,
        }
    }
}
