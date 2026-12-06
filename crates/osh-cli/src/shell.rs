use std::collections::BTreeMap;

#[derive(Debug, Clone, Default)]
pub struct ShellState {
    aliases: BTreeMap<String, String>,
    abbreviations: BTreeMap<String, String>,
    prompt: Option<String>,
    pub config_errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellDirective {
    Alias { name: String, value: String },
    Abbreviation { name: String, value: String },
    Prompt(String),
    Source(String),
}

impl ShellState {
    pub fn parse_directive(line: &str) -> Result<Option<ShellDirective>, String> {
        let words = shell_words::split(line).map_err(|error| error.to_string())?;
        let Some(command) = words.first().map(String::as_str) else {
            return Ok(None);
        };
        match command {
            "alias" | "abbr" => {
                let (name, value) = parse_named_value(&words[1..])?;
                Ok(Some(if command == "alias" {
                    ShellDirective::Alias { name, value }
                } else {
                    ShellDirective::Abbreviation { name, value }
                }))
            }
            "prompt" => {
                let value = words
                    .get(1..)
                    .filter(|rest| !rest.is_empty())
                    .ok_or_else(|| "prompt requires a template such as `{cwd} ❯ `".to_owned())?;
                Ok(Some(ShellDirective::Prompt(value.join(" "))))
            }
            "set" if words.get(1).map(String::as_str) == Some("prompt") => {
                let value = words
                    .get(2..)
                    .filter(|rest| !rest.is_empty())
                    .ok_or_else(|| {
                        "set prompt requires a template such as `{cwd} ❯ `".to_owned()
                    })?;
                Ok(Some(ShellDirective::Prompt(value.join(" "))))
            }
            "source" if words.len() == 2 => Ok(Some(ShellDirective::Source(words[1].clone()))),
            "source" => Err("source requires exactly one file path".to_owned()),
            _ => Ok(None),
        }
    }

    pub fn apply(&mut self, directive: ShellDirective) {
        match directive {
            ShellDirective::Alias { name, value } => {
                self.aliases.insert(name, value);
            }
            ShellDirective::Abbreviation { name, value } => {
                self.abbreviations.insert(name, value);
            }
            ShellDirective::Prompt(prompt) => self.prompt = Some(prompt),
            ShellDirective::Source(_) => {}
        }
    }

    pub fn expand_interactive(&self, line: &str) -> String {
        let abbreviations = self.expand_with(line, &self.abbreviations);
        self.expand_with(&abbreviations, &self.aliases)
    }

    pub fn expand_aliases(&self, line: &str) -> String {
        self.expand_with(line, &self.aliases)
    }

    pub fn alias_names(&self) -> impl Iterator<Item = &str> {
        self.aliases.keys().map(String::as_str)
    }

    pub fn prompt_template(&self) -> Option<&str> {
        self.prompt.as_deref()
    }

    fn expand_with(&self, line: &str, replacements: &BTreeMap<String, String>) -> String {
        let mut current = line.to_owned();
        for _ in 0..16 {
            let (next, changed) = expand_once(&current, replacements);
            current = next;
            if !changed {
                break;
            }
        }
        current
    }
}

fn parse_named_value(words: &[String]) -> Result<(String, String), String> {
    let (name, value) = match words {
        [assignment] => assignment
            .split_once('=')
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .ok_or_else(|| "expected NAME=VALUE".to_owned())?,
        [name, value] => (name.clone(), value.clone()),
        _ => return Err("expected alias NAME=VALUE or NAME VALUE".to_owned()),
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        return Err(format!("invalid alias name `{name}`"));
    }
    Ok((name, value))
}

fn expand_once(line: &str, replacements: &BTreeMap<String, String>) -> (String, bool) {
    let mut output = String::with_capacity(line.len());
    let mut index = 0;
    let mut command_position = true;
    let mut changed = false;
    while index < line.len() {
        let rest = &line[index..];
        let character = rest.chars().next().expect("non-empty remainder");
        if character.is_whitespace() {
            output.push(character);
            index += character.len_utf8();
            continue;
        }
        if matches!(character, '\'' | '"') {
            let start = index;
            index += character.len_utf8();
            let mut escaped = false;
            while index < line.len() {
                let current = line[index..].chars().next().expect("character");
                index += current.len_utf8();
                if current == character && !escaped {
                    break;
                }
                escaped = current == '\\' && !escaped;
                if current != '\\' {
                    escaped = false;
                }
            }
            output.push_str(&line[start..index]);
            command_position = false;
            continue;
        }
        if let Some((operator, width, connector)) = shell_operator(rest) {
            output.push_str(operator);
            index += width;
            command_position = connector;
            continue;
        }
        let start = index;
        while index < line.len() {
            let current = line[index..].chars().next().expect("character");
            if current.is_whitespace() || shell_operator(&line[index..]).is_some() {
                break;
            }
            index += current.len_utf8();
        }
        let word = &line[start..index];
        if command_position && let Some(replacement) = replacements.get(word) {
            output.push_str(replacement);
            changed = true;
        } else {
            output.push_str(word);
        }
        command_position = false;
    }
    (output, changed)
}

fn shell_operator(input: &str) -> Option<(&str, usize, bool)> {
    for (operator, connector) in [
        ("2>&1", false),
        ("2>>", false),
        ("&&", true),
        ("||", true),
        ("2>", false),
        (">>", false),
        ("|", true),
        (";", true),
        ("&", true),
        (">", false),
        ("<", false),
    ] {
        if input.starts_with(operator) {
            return Some((operator, operator.len(), connector));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{ShellDirective, ShellState};

    #[test]
    fn parses_aliases_abbreviations_prompts_and_sources() {
        assert_eq!(
            ShellState::parse_directive("alias ll='ls -la'"),
            Ok(Some(ShellDirective::Alias {
                name: "ll".to_owned(),
                value: "ls -la".to_owned()
            }))
        );
        assert_eq!(
            ShellState::parse_directive("abbr gco='git checkout'"),
            Ok(Some(ShellDirective::Abbreviation {
                name: "gco".to_owned(),
                value: "git checkout".to_owned()
            }))
        );
        assert_eq!(
            ShellState::parse_directive("prompt '{cwd} ❯ '"),
            Ok(Some(ShellDirective::Prompt("{cwd} ❯ ".to_owned())))
        );
        assert_eq!(
            ShellState::parse_directive("source ~/.config/osh/work.osh"),
            Ok(Some(ShellDirective::Source(
                "~/.config/osh/work.osh".to_owned()
            )))
        );
    }

    #[test]
    fn expands_aliases_and_abbreviations_at_command_positions() {
        let mut shell = ShellState::default();
        shell.apply(ShellDirective::Alias {
            name: "ll".to_owned(),
            value: "ls -la".to_owned(),
        });
        shell.apply(ShellDirective::Abbreviation {
            name: "gs".to_owned(),
            value: "git status".to_owned(),
        });

        assert_eq!(
            shell.expand_interactive("ll /tmp && gs --short"),
            "ls -la /tmp && git status --short"
        );
        assert_eq!(shell.expand_aliases("printf 'll'"), "printf 'll'");
    }
}
