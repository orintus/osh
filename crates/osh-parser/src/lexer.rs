use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ParseError {
    #[error("command is empty")]
    EmptyCommand,
    #[error("unterminated {quote} quote at character {offset}")]
    UnterminatedQuote { quote: char, offset: usize },
    #[error("trailing escape at character {offset}")]
    TrailingEscape { offset: usize },
    #[error("unsupported shell operator `{operator}` at character {offset}")]
    UnsupportedOperator { operator: char, offset: usize },
    #[error("unsupported expansion or glob character `{character}` at character {offset}")]
    UnsupportedExpansion { character: char, offset: usize },
    #[error("command name is empty")]
    EmptyCommandName,
    #[error("pipeline stage is empty at character {offset}")]
    EmptyPipelineStage { offset: usize },
    #[error("redirection `{operator}` at character {offset} requires a target path")]
    MissingRedirectTarget {
        operator: &'static str,
        offset: usize,
    },
    #[error("unterminated heredoc `{delimiter}` starting at character {offset}")]
    UnterminatedHeredoc { delimiter: String, offset: usize },
    #[error("invalid usage for builtin `{name}`; expected `{usage}`")]
    InvalidBuiltin {
        name: &'static str,
        usage: &'static str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    Word(String),
    Pipe,
    Sequence,
    Background,
    AndIf,
    OrIf,
    RedirectInput,
    Heredoc { delimiter: String, body: String },
    RedirectOutput,
    RedirectAppend,
    RedirectStderr,
    RedirectStderrAppend,
    RedirectStderrToStdout,
}

pub fn lex(source: &str) -> Result<Vec<Token>, ParseError> {
    let mut chars = source.char_indices().peekable();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut word_started = false;

    while let Some((offset, character)) = chars.next() {
        match character {
            '\n' => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
                tokens.push(Token {
                    kind: TokenKind::Sequence,
                    offset,
                });
            }
            character if character.is_whitespace() => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
            }
            '\'' => {
                word_started = true;
                read_single_quoted(&mut chars, &mut current, offset)?;
            }
            '"' => {
                word_started = true;
                read_double_quoted(&mut chars, &mut current, offset)?;
            }
            '\\' => {
                word_started = true;
                let Some((_, escaped)) = chars.next() else {
                    return Err(ParseError::TrailingEscape { offset });
                };
                if escaped != '\n' {
                    current.push(escaped);
                }
            }
            '2' if !word_started && chars.peek().is_some_and(|(_, next)| *next == '>') => {
                chars.next();
                if chars.peek().is_some_and(|(_, next)| *next == '&') {
                    chars.next();
                    let Some((_, descriptor)) = chars.next() else {
                        return Err(ParseError::MissingRedirectTarget {
                            operator: "2>&",
                            offset,
                        });
                    };
                    if descriptor != '1' {
                        return Err(ParseError::UnsupportedOperator {
                            operator: descriptor,
                            offset,
                        });
                    }
                    tokens.push(Token {
                        kind: TokenKind::RedirectStderrToStdout,
                        offset,
                    });
                    continue;
                }
                let append = chars.peek().is_some_and(|(_, next)| *next == '>');
                if append {
                    chars.next();
                }
                tokens.push(Token {
                    kind: if append {
                        TokenKind::RedirectStderrAppend
                    } else {
                        TokenKind::RedirectStderr
                    },
                    offset,
                });
            }
            '|' => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
                let or_if = chars.peek().is_some_and(|(_, next)| *next == '|');
                if or_if {
                    chars.next();
                }
                tokens.push(Token {
                    kind: if or_if {
                        TokenKind::OrIf
                    } else {
                        TokenKind::Pipe
                    },
                    offset,
                });
            }
            '<' => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
                if chars.peek().is_some_and(|(_, next)| *next == '<') {
                    let (delimiter, body) = read_heredoc(&mut chars, offset)?;
                    tokens.push(Token {
                        kind: TokenKind::Heredoc { delimiter, body },
                        offset,
                    });
                } else {
                    tokens.push(Token {
                        kind: TokenKind::RedirectInput,
                        offset,
                    });
                }
            }
            '>' => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
                let append = chars.peek().is_some_and(|(_, next)| *next == '>');
                if append {
                    chars.next();
                }
                tokens.push(Token {
                    kind: if append {
                        TokenKind::RedirectAppend
                    } else {
                        TokenKind::RedirectOutput
                    },
                    offset,
                });
            }
            '&' => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
                let and_if = chars.peek().is_some_and(|(_, next)| *next == '&');
                if and_if {
                    chars.next();
                }
                tokens.push(Token {
                    kind: if and_if {
                        TokenKind::AndIf
                    } else {
                        TokenKind::Background
                    },
                    offset,
                });
            }
            ';' => {
                push_word(&mut tokens, &mut current, &mut word_started, offset);
                tokens.push(Token {
                    kind: TokenKind::Sequence,
                    offset,
                });
            }
            '#' if !word_started => {
                while chars.peek().is_some_and(|(_, next)| *next != '\n') {
                    chars.next();
                }
            }
            '(' | ')' => {
                return Err(ParseError::UnsupportedOperator {
                    operator: character,
                    offset,
                });
            }
            '$' | '*' | '?' | '[' => {
                return Err(ParseError::UnsupportedExpansion { character, offset });
            }
            _ => {
                word_started = true;
                current.push(character);
            }
        }
    }

    push_word(&mut tokens, &mut current, &mut word_started, source.len());
    if tokens.is_empty() {
        return Err(ParseError::EmptyCommand);
    }
    Ok(tokens)
}

fn push_word(
    tokens: &mut Vec<Token>,
    current: &mut String,
    word_started: &mut bool,
    offset: usize,
) {
    if !*word_started {
        return;
    }
    tokens.push(Token {
        kind: TokenKind::Word(std::mem::take(current)),
        offset,
    });
    *word_started = false;
}

fn read_single_quoted(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    output: &mut String,
    quote_offset: usize,
) -> Result<(), ParseError> {
    for (_, character) in chars.by_ref() {
        if character == '\'' {
            return Ok(());
        }
        output.push(character);
    }
    Err(ParseError::UnterminatedQuote {
        quote: '\'',
        offset: quote_offset,
    })
}

fn read_double_quoted(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    output: &mut String,
    quote_offset: usize,
) -> Result<(), ParseError> {
    while let Some((offset, character)) = chars.next() {
        match character {
            '"' => return Ok(()),
            '\\' => {
                let Some((_, escaped)) = chars.next() else {
                    return Err(ParseError::TrailingEscape { offset });
                };
                match escaped {
                    '"' | '\\' | '$' | '`' => output.push(escaped),
                    '\n' => {}
                    _ => {
                        output.push('\\');
                        output.push(escaped);
                    }
                }
            }
            '$' | '`' => {
                return Err(ParseError::UnsupportedExpansion { character, offset });
            }
            _ => output.push(character),
        }
    }
    Err(ParseError::UnterminatedQuote {
        quote: '"',
        offset: quote_offset,
    })
}

fn read_heredoc(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    offset: usize,
) -> Result<(String, String), ParseError> {
    chars.next();
    while chars
        .peek()
        .is_some_and(|(_, character)| matches!(character, ' ' | '\t'))
    {
        chars.next();
    }
    let mut delimiter = String::new();
    let quote = chars
        .peek()
        .and_then(|(_, character)| matches!(character, '\'' | '"').then_some(*character));
    if quote.is_some() {
        chars.next();
    }
    while let Some((_, character)) = chars.peek() {
        if quote == Some(*character) {
            chars.next();
            break;
        }
        if quote.is_none() && character.is_whitespace() {
            break;
        }
        delimiter.push(*character);
        chars.next();
    }
    if delimiter.is_empty() {
        return Err(ParseError::MissingRedirectTarget {
            operator: "<<",
            offset,
        });
    }
    for (_, character) in chars.by_ref() {
        if character == '\n' {
            break;
        }
    }

    let mut body = String::new();
    let mut line = String::new();
    for (_, character) in chars {
        if character == '\n' {
            let content = line.strip_suffix('\r').unwrap_or(&line);
            if content == delimiter {
                return Ok((delimiter, body));
            }
            body.push_str(content);
            body.push('\n');
            line.clear();
        } else {
            line.push(character);
        }
    }
    if line.strip_suffix('\r').unwrap_or(&line) == delimiter {
        return Ok((delimiter, body));
    }
    Err(ParseError::UnterminatedHeredoc { delimiter, offset })
}

#[cfg(test)]
mod tests {
    use super::{ParseError, TokenKind, lex};

    #[test]
    fn preserves_empty_arguments_and_quoted_operators() {
        let tokens = lex(r#"printf '<%s>\n' "" "a|b" "a b""#).expect("valid shell words");
        let words = tokens
            .into_iter()
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            words,
            [
                TokenKind::Word("printf".to_owned()),
                TokenKind::Word("<%s>\\n".to_owned()),
                TokenKind::Word(String::new()),
                TokenKind::Word("a|b".to_owned()),
                TokenKind::Word("a b".to_owned()),
            ]
        );
    }

    #[test]
    fn tokenizes_pipeline_and_redirections() {
        let tokens = lex("cat < in | grep x > out 2>> err").expect("valid shell syntax");
        let kinds = tokens
            .into_iter()
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            [
                TokenKind::Word("cat".to_owned()),
                TokenKind::RedirectInput,
                TokenKind::Word("in".to_owned()),
                TokenKind::Pipe,
                TokenKind::Word("grep".to_owned()),
                TokenKind::Word("x".to_owned()),
                TokenKind::RedirectOutput,
                TokenKind::Word("out".to_owned()),
                TokenKind::RedirectStderrAppend,
                TokenKind::Word("err".to_owned()),
            ]
        );
    }

    #[test]
    fn distinguishes_background_and_and_if() {
        let tokens = lex("printf a & printf b && printf c").expect("valid shell syntax");
        let kinds = tokens
            .into_iter()
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            [
                TokenKind::Word("printf".to_owned()),
                TokenKind::Word("a".to_owned()),
                TokenKind::Background,
                TokenKind::Word("printf".to_owned()),
                TokenKind::Word("b".to_owned()),
                TokenKind::AndIf,
                TokenKind::Word("printf".to_owned()),
                TokenKind::Word("c".to_owned()),
            ]
        );
    }

    #[test]
    fn newlines_separate_script_commands_and_comments_are_ignored() {
        let tokens = lex("printf one\n# ignored\nprintf '# two'\n").expect("script syntax");
        let kinds = tokens
            .into_iter()
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            [
                TokenKind::Word("printf".to_owned()),
                TokenKind::Word("one".to_owned()),
                TokenKind::Sequence,
                TokenKind::Sequence,
                TokenKind::Word("printf".to_owned()),
                TokenKind::Word("# two".to_owned()),
                TokenKind::Sequence,
            ]
        );
    }

    #[test]
    fn rejects_unterminated_quotes() {
        let error = lex("printf \"unfinished").expect_err("quote must terminate");

        assert!(matches!(
            error,
            ParseError::UnterminatedQuote { quote: '"', .. }
        ));
    }

    #[test]
    fn reads_literal_heredoc_bodies() {
        let tokens = lex("cat <<EOF\nhello | world\nEOF").expect("heredoc should lex");

        assert_eq!(
            tokens[1].kind,
            TokenKind::Heredoc {
                delimiter: "EOF".to_owned(),
                body: "hello | world\n".to_owned(),
            }
        );
    }
}
