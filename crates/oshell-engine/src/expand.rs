use std::process;

use oshell_protocol::SecurityProfile;

use crate::Session;

pub fn expand_variables(source: &str, session: &Session) -> Result<String, String> {
    let source = expand_tilde(source, session)?;
    let mut output = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\'' => {
                output.push(character);
                for next in chars.by_ref() {
                    output.push(next);
                    if next == '\'' {
                        break;
                    }
                }
            }
            '"' => {
                output.push(character);
                while let Some(next) = chars.next() {
                    if next == '"' {
                        output.push(next);
                        break;
                    }
                    if next == '$' {
                        let value = read_variable(&mut chars, session)?;
                        output.push_str(&escape_double_quoted(&value));
                    } else {
                        output.push(next);
                    }
                }
            }
            '$' => {
                let value = read_variable(&mut chars, session)?;
                output.push_str(&quote_unquoted_fields(&value));
            }
            _ => output.push(character),
        }
    }
    expand_globs(&output, session.cwd())
}

fn expand_tilde(source: &str, session: &Session) -> Result<String, String> {
    let home = session.environment().get("HOME");
    let mut output = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut quote = None;
    let mut word_start = true;
    while let Some(character) = chars.next() {
        if let Some(active) = quote {
            output.push(character);
            if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                word_start = false;
                output.push(character);
            }
            '~' if word_start => {
                let mut suffix = String::new();
                while let Some(next) = chars.peek().copied() {
                    if next.is_whitespace() || "|&;<>()".contains(next) {
                        break;
                    }
                    suffix.push(next);
                    chars.next();
                }
                if (suffix.is_empty() || suffix.starts_with('/'))
                    && let Some(home) = home
                {
                    output.push_str(&single_quote(&format!("{home}{suffix}")));
                } else {
                    output.push('~');
                    output.push_str(&suffix);
                }
                word_start = false;
            }
            value if value.is_whitespace() || "|&;<>()".contains(value) => {
                output.push(value);
                word_start = true;
            }
            _ => {
                output.push(character);
                word_start = false;
            }
        }
    }
    Ok(output)
}

fn read_variable(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    session: &Session,
) -> Result<String, String> {
    match chars.peek().copied() {
        Some('?') => {
            chars.next();
            Ok(session.last_exit_code().to_string())
        }
        Some('{') => {
            chars.next();
            let mut expression = String::new();
            for character in chars.by_ref() {
                if character == '}' {
                    break;
                }
                expression.push(character);
            }
            let (name, default) = expression
                .split_once(":-")
                .map_or((expression.as_str(), None), |(name, default)| {
                    (name, Some(default))
                });
            validate_name(name)?;
            Ok(session
                .environment()
                .get(name)
                .cloned()
                .or_else(|| default.map(str::to_owned))
                .unwrap_or_default())
        }
        Some('(') => {
            if session.policy().profile() != SecurityProfile::Local {
                return Err(
                    "command substitution is currently supported only in local mode".to_owned(),
                );
            }
            chars.next();
            let mut depth = 1_u32;
            let mut command = String::new();
            let mut quote = None;
            for character in chars.by_ref() {
                if let Some(active) = quote {
                    command.push(character);
                    if character == active {
                        quote = None;
                    }
                    continue;
                }
                match character {
                    '\'' | '"' => {
                        quote = Some(character);
                        command.push(character);
                    }
                    '(' => {
                        depth += 1;
                        command.push(character);
                    }
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        command.push(character);
                    }
                    _ => command.push(character),
                }
            }
            if depth != 0 {
                return Err("unterminated command substitution".to_owned());
            }
            let executable = std::env::current_exe()
                .map_err(|error| format!("failed to locate oshell executable: {error}"))?;
            let output = process::Command::new(executable)
                .args(["-c", &command])
                .envs(session.environment())
                .output()
                .map_err(|error| format!("failed to run command substitution: {error}"))?;
            if !output.status.success() {
                return Err(format!(
                    "command substitution exited with {}: {}",
                    output.status.code().unwrap_or(1),
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            Ok(String::from_utf8_lossy(&output.stdout)
                .trim_end_matches('\n')
                .to_owned())
        }
        Some(character) if character == '_' || character.is_ascii_alphabetic() => {
            let mut name = String::new();
            while let Some(character) = chars.peek().copied() {
                if character == '_' || character.is_ascii_alphanumeric() {
                    name.push(character);
                    chars.next();
                } else {
                    break;
                }
            }
            Ok(session
                .environment()
                .get(&name)
                .cloned()
                .unwrap_or_default())
        }
        Some(character) => Err(format!(
            "unsupported variable expansion after `$`: `{character}`"
        )),
        None => Ok("$".to_owned()),
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) if first == '_' || first.is_ascii_alphabetic() => {}
        _ => return Err(format!("invalid environment variable name `{name}`")),
    }
    if characters.any(|character| character != '_' && !character.is_ascii_alphanumeric()) {
        return Err(format!("invalid environment variable name `{name}`"));
    }
    Ok(())
}

fn quote_unquoted_fields(value: &str) -> String {
    value
        .split_whitespace()
        .map(single_quote)
        .collect::<Vec<_>>()
        .join(" ")
}

fn single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn escape_double_quoted(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`")
}

fn expand_globs(source: &str, cwd: &std::path::Path) -> Result<String, String> {
    let mut output = String::with_capacity(source.len());
    let mut token = String::new();
    let mut quote: Option<char> = None;
    let mut token_quoted = false;

    let flush =
        |output: &mut String, token: &mut String, quoted: &mut bool| -> Result<(), String> {
            if token.is_empty() {
                return Ok(());
            }
            if !*quoted && token.contains(['*', '?', '[']) {
                let pattern = if std::path::Path::new(token.as_str()).is_absolute() {
                    token.clone()
                } else {
                    cwd.join(token.as_str()).to_string_lossy().into_owned()
                };
                let mut matches = glob::glob(&pattern)
                    .map_err(|error| format!("invalid glob `{}`: {error}", token))?
                    .filter_map(Result::ok)
                    .collect::<Vec<_>>();
                matches.sort();
                if !matches.is_empty() {
                    let rendered = matches
                        .iter()
                        .map(|path| {
                            let display = if std::path::Path::new(token.as_str()).is_absolute() {
                                path.to_path_buf()
                            } else {
                                path.strip_prefix(cwd).unwrap_or(path).to_path_buf()
                            };
                            single_quote(&display.to_string_lossy())
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    output.push_str(&rendered);
                    token.clear();
                    *quoted = false;
                    return Ok(());
                }
                token.chars().for_each(|character| {
                    if matches!(character, '*' | '?' | '[') {
                        output.push('\\');
                    }
                    output.push(character);
                });
                token.clear();
                *quoted = false;
                return Ok(());
            }
            output.push_str(token);
            token.clear();
            *quoted = false;
            Ok(())
        };

    for character in source.chars() {
        if let Some(active) = quote {
            token.push(character);
            if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                token_quoted = true;
                token.push(character);
            }
            '\\' => {
                token_quoted = true;
                token.push(character);
            }
            value if value.is_whitespace() || "|&;<>()".contains(value) => {
                flush(&mut output, &mut token, &mut token_quoted)?;
                output.push(character);
            }
            _ => token.push(character),
        }
    }
    flush(&mut output, &mut token, &mut token_quoted)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::expand_variables;
    use crate::Session;

    #[test]
    fn expands_environment_defaults_and_status() {
        let mut session = Session::new("test", ".").expect("session");
        session.set_environment("NAME", "hello world");
        session.set_last_exit_code(7);

        let expanded = expand_variables("printf '%s' \"$NAME\" ${MISSING:-fallback} $?", &session)
            .expect("expansion");

        assert_eq!(expanded, "printf '%s' \"hello world\" 'fallback' '7'");
    }

    #[test]
    fn expands_unquoted_tilde_but_not_quoted_tilde() {
        let mut session = Session::new("test", ".").expect("session");
        session.set_environment("HOME", "/home/tester");

        let expanded =
            expand_variables("printf '%s' ~ ~/src '~' \"~\"", &session).expect("expansion");

        assert_eq!(
            expanded,
            "printf '%s' '/home/tester' '/home/tester/src' '~' \"~\""
        );
    }
}
