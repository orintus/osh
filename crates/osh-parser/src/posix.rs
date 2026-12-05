use std::path::PathBuf;

use osh_protocol::Program;

use crate::{
    ParseError,
    ast::{self, CommandStage, FileRedirect, Pipeline, StageRedirects},
    lexer::{Token, TokenKind, lex},
    lower::lower_program,
};

pub fn parse_posix(source: &str) -> Result<Program, ParseError> {
    let tokens = lex(source)?;
    let program = parse_tokens(&tokens)?;
    lower_program(program)
}

fn parse_tokens(tokens: &[Token]) -> Result<ast::Program, ParseError> {
    let mut statements = Vec::new();
    let mut and_or_start = 0;
    let mut stages = Vec::new();
    let mut words = Vec::new();
    let mut redirects = StageRedirects::default();
    let mut index = 0;

    while index < tokens.len() {
        match &tokens[index].kind {
            TokenKind::Word(word) => {
                words.push(word.clone());
                index += 1;
            }
            TokenKind::Pipe => {
                finish_stage(
                    &mut stages,
                    &mut words,
                    &mut redirects,
                    tokens[index].offset,
                )?;
                index += 1;
            }
            TokenKind::RedirectStderrToStdout => {
                redirects.stderr = None;
                redirects.stderr_to_stdout = true;
                index += 1;
            }
            TokenKind::Heredoc { body, .. } => {
                redirects.stdin = None;
                redirects.stdin_data = Some(body.clone());
                index += 1;
            }
            kind @ (TokenKind::Sequence
            | TokenKind::Background
            | TokenKind::AndIf
            | TokenKind::OrIf) => {
                if words.is_empty() && stages.is_empty() {
                    if matches!(kind, TokenKind::Sequence) {
                        index += 1;
                        continue;
                    }
                    return Err(ParseError::EmptyPipelineStage {
                        offset: tokens[index].offset,
                    });
                }
                finish_stage(
                    &mut stages,
                    &mut words,
                    &mut redirects,
                    tokens[index].offset,
                )?;
                statements.push(ast::Statement {
                    pipeline: Pipeline {
                        stages: std::mem::take(&mut stages),
                    },
                    connector: match kind {
                        TokenKind::Sequence | TokenKind::Background => ast::Connector::Always,
                        TokenKind::AndIf => ast::Connector::And,
                        TokenKind::OrIf => ast::Connector::Or,
                        _ => unreachable!(),
                    },
                    background: false,
                });
                if matches!(kind, TokenKind::Background) {
                    for statement in &mut statements[and_or_start..] {
                        statement.background = true;
                    }
                }
                index += 1;
                if matches!(kind, TokenKind::Sequence | TokenKind::Background) {
                    and_or_start = statements.len();
                }
            }
            kind @ (TokenKind::RedirectInput
            | TokenKind::RedirectOutput
            | TokenKind::RedirectAppend
            | TokenKind::RedirectStderr
            | TokenKind::RedirectStderrAppend) => {
                let operator = redirect_name(kind);
                let Some(target) = tokens.get(index + 1) else {
                    return Err(ParseError::MissingRedirectTarget {
                        operator,
                        offset: tokens[index].offset,
                    });
                };
                let TokenKind::Word(path) = &target.kind else {
                    return Err(ParseError::MissingRedirectTarget {
                        operator,
                        offset: tokens[index].offset,
                    });
                };
                let path = PathBuf::from(path);
                match kind {
                    TokenKind::RedirectInput => {
                        redirects.stdin = Some(path);
                        redirects.stdin_data = None;
                    }
                    TokenKind::RedirectOutput => {
                        redirects.stdout = Some(FileRedirect {
                            path,
                            append: false,
                        });
                    }
                    TokenKind::RedirectAppend => {
                        redirects.stdout = Some(FileRedirect { path, append: true });
                    }
                    TokenKind::RedirectStderr => {
                        redirects.stderr = Some(FileRedirect {
                            path,
                            append: false,
                        });
                        redirects.stderr_to_stdout = false;
                    }
                    TokenKind::RedirectStderrAppend => {
                        redirects.stderr = Some(FileRedirect { path, append: true });
                        redirects.stderr_to_stdout = false;
                    }
                    _ => unreachable!(),
                }
                index += 2;
            }
        }
    }

    if !words.is_empty() || !stages.is_empty() {
        finish_stage(&mut stages, &mut words, &mut redirects, source_end(tokens))?;
        statements.push(ast::Statement {
            pipeline: Pipeline { stages },
            connector: ast::Connector::Always,
            background: false,
        });
    }
    if statements.is_empty() {
        return Err(ParseError::EmptyCommand);
    }
    Ok(ast::Program { statements })
}

fn finish_stage(
    stages: &mut Vec<CommandStage>,
    words: &mut Vec<String>,
    redirects: &mut StageRedirects,
    offset: usize,
) -> Result<(), ParseError> {
    if words.is_empty() {
        return Err(ParseError::EmptyPipelineStage { offset });
    }
    stages.push(CommandStage {
        words: std::mem::take(words),
        redirects: std::mem::take(redirects),
    });
    Ok(())
}

fn redirect_name(kind: &TokenKind) -> &'static str {
    match kind {
        TokenKind::RedirectInput => "<",
        TokenKind::Heredoc { .. } => "<<",
        TokenKind::RedirectOutput => ">",
        TokenKind::RedirectAppend => ">>",
        TokenKind::RedirectStderr => "2>",
        TokenKind::RedirectStderrAppend => "2>>",
        TokenKind::RedirectStderrToStdout => "2>&1",
        _ => "",
    }
}

fn source_end(tokens: &[Token]) -> usize {
    tokens.last().map_or(0, |token| token.offset)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::parse_posix;

    #[test]
    fn parses_pipeline_stages() {
        let program = parse_posix("printf hello | wc -c").expect("pipeline should parse");
        let pipeline = &program.statements[0].pipeline;

        assert_eq!(pipeline.stages.len(), 2);
        assert!(matches!(
            &pipeline.stages[0].command,
            osh_protocol::StageCommand::External(command) if command.executable == "printf"
        ));
        assert!(matches!(
            &pipeline.stages[1].command,
            osh_protocol::StageCommand::External(command) if command.executable == "wc"
        ));
    }

    #[test]
    fn parses_all_supported_redirections() {
        let program = parse_posix("cat < input | grep x > output 2>> errors")
            .expect("redirects should parse");
        let pipeline = &program.statements[0].pipeline;
        let stage = &pipeline.stages[1];

        assert_eq!(
            pipeline.stages[0].redirects.stdin,
            Some(PathBuf::from("input"))
        );
        assert_eq!(
            stage.redirects.stdout,
            Some(osh_protocol::FileRedirect {
                path: PathBuf::from("output"),
                append: false,
            })
        );
        assert_eq!(
            stage.redirects.stderr,
            Some(osh_protocol::FileRedirect {
                path: PathBuf::from("errors"),
                append: true,
            })
        );
    }

    #[test]
    fn rejects_trailing_pipe() {
        let error = parse_posix("printf hello |").expect_err("trailing pipe");

        assert!(error.to_string().contains("pipeline stage is empty"));
    }

    #[test]
    fn parses_session_builtins_into_the_shared_ir() {
        let cd = parse_posix("cd src").expect("cd should parse");
        assert!(matches!(
            &cd.statements[0].pipeline.stages[0].command,
            osh_protocol::StageCommand::Builtin(osh_protocol::SessionOperation::Cd {
                path: Some(path)
            }) if path == &PathBuf::from("src")
        ));

        let export = parse_posix("export MODE=test").expect("export should parse");
        assert!(matches!(
            &export.statements[0].pipeline.stages[0].command,
            osh_protocol::StageCommand::Builtin(osh_protocol::SessionOperation::Export {
                key,
                value
            }) if key == "MODE" && value == "test"
        ));
    }

    #[test]
    fn parses_sequence_and_short_circuit_connectors() {
        let program =
            parse_posix("true && printf ok || printf fail; printf end").expect("statement program");

        assert_eq!(program.statements.len(), 4);
        assert_eq!(
            program.statements[0].connector,
            osh_protocol::Connector::And
        );
        assert_eq!(program.statements[1].connector, osh_protocol::Connector::Or);
        assert_eq!(
            program.statements[2].connector,
            osh_protocol::Connector::Always
        );
    }

    #[test]
    fn marks_and_or_lists_as_background() {
        let program =
            parse_posix("true && printf background & printf foreground").expect("background list");

        assert_eq!(program.statements.len(), 3);
        assert!(program.statements[0].background);
        assert!(program.statements[1].background);
        assert!(!program.statements[2].background);
    }

    #[test]
    fn parses_trailing_background_marker() {
        let program = parse_posix("printf background &").expect("trailing background marker");

        assert_eq!(program.statements.len(), 1);
        assert!(program.statements[0].background);
    }

    #[test]
    fn parses_stderr_to_stdout_redirection() {
        let program = parse_posix("cmd 2>&1 | cat").expect("stderr merge should parse");
        let stage = &program.statements[0].pipeline.stages[0];

        assert!(stage.redirects.stderr_to_stdout);
        assert!(stage.redirects.stderr.is_none());
    }

    #[test]
    fn parses_heredoc_as_literal_stdin_data() {
        let program =
            parse_posix("cat <<EOF\nhello\nEOF\n| wc -l").expect("heredoc pipeline should parse");
        let stage = &program.statements[0].pipeline.stages[0];

        assert_eq!(stage.redirects.stdin_data.as_deref(), Some("hello\n"));
    }
}
