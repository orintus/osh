use std::{
    borrow::Cow,
    collections::BTreeSet,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

use oshell_engine::Session;
use oshell_protocol::{Capability, SecurityProfile};
use rustyline::{
    Context, Helper,
    completion::{Completer, Pair},
    highlight::{CmdKind, Highlighter},
    hint::Hinter,
    validate::Validator,
};

const BUILTINS: &[&str] = &[
    "cd",
    "pwd",
    "export",
    "unset",
    "tx.begin",
    "tx.commit",
    "tx.rollback",
    "clear",
    "exit",
    "quit",
];

#[must_use]
pub fn color_enabled() -> bool {
    color_enabled_for(
        env::var_os("NO_COLOR").is_some(),
        env::var("TERM").ok().as_deref(),
    )
}

fn color_enabled_for(no_color: bool, term: Option<&str>) -> bool {
    !no_color && term != Some("dumb")
}

pub struct TtyHelper {
    context: Mutex<CompletionContext>,
    command_cache: Mutex<CommandCache>,
    color: bool,
}

#[derive(Clone)]
struct CompletionContext {
    cwd: PathBuf,
    path: String,
    environment_names: BTreeSet<String>,
    managed_root: Option<PathBuf>,
    execute_allowed: bool,
}

#[derive(Default)]
struct CommandCache {
    path: String,
    commands: Vec<String>,
}

impl TtyHelper {
    #[must_use]
    pub fn from_session(session: &Session, color: bool) -> Self {
        Self {
            context: Mutex::new(CompletionContext::from_session(session)),
            command_cache: Mutex::new(CommandCache::default()),
            color,
        }
    }

    pub fn update_context(&self, session: &Session) {
        *self
            .context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            CompletionContext::from_session(session);
    }

    fn context(&self) -> CompletionContext {
        self.context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl CompletionContext {
    fn from_session(session: &Session) -> Self {
        let mut environment_names = session
            .environment()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        if session.policy().profile() == SecurityProfile::Local {
            environment_names.extend(env::vars_os().filter_map(|(key, _)| key.into_string().ok()));
        }
        let path = session
            .environment()
            .get("PATH")
            .cloned()
            .or_else(|| env::var("PATH").ok())
            .unwrap_or_default();
        Self {
            cwd: session.cwd().to_path_buf(),
            path,
            environment_names,
            managed_root: session.policy().workspace_root().map(Path::to_path_buf),
            execute_allowed: session.policy().allows(Capability::ExecuteCommand),
        }
    }
}

impl Helper for TtyHelper {}
impl Validator for TtyHelper {}

impl Hinter for TtyHelper {
    type Hint = String;
}

impl Highlighter for TtyHelper {
    fn highlight<'l>(&self, line: &'l str, _pos: usize) -> Cow<'l, str> {
        if !self.color {
            return Cow::Borrowed(line);
        }
        Cow::Owned(highlight_shell(line))
    }

    fn highlight_char(&self, _line: &str, _pos: usize, _kind: CmdKind) -> bool {
        self.color
    }
}

impl Completer for TtyHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _context: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let context = self.context();
        let (start, prefix) = completion_prefix(line, pos);
        if prefix.starts_with('$') {
            return Ok((
                start,
                complete_environment(&context.environment_names, prefix),
            ));
        }

        let before = line[..start].trim_end();
        let kind = if is_command_position(before) {
            CompletionKind::Command
        } else {
            CompletionKind::Path
        };
        let mut candidates = match kind {
            CompletionKind::Command => complete_commands(self, &context, prefix),
            CompletionKind::Path => complete_paths(&context, prefix),
        };
        candidates.sort_by(|left, right| left.replacement.cmp(&right.replacement));
        candidates.dedup_by(|left, right| left.replacement == right.replacement);
        Ok((start, candidates))
    }
}

#[derive(Clone, Copy)]
enum CompletionKind {
    Command,
    Path,
}

fn completion_prefix(line: &str, pos: usize) -> (usize, &str) {
    let pos = pos.min(line.len());
    let mut start = pos;
    for (offset, character) in line[..pos].char_indices().rev() {
        if character.is_whitespace() || is_completion_break(character) {
            break;
        }
        start = offset;
    }
    (start, &line[start..pos])
}

fn is_completion_break(character: char) -> bool {
    matches!(character, '|' | ';' | '&' | '<' | '>')
}

fn is_command_position(before: &str) -> bool {
    let trimmed = before.trim_end();
    trimmed.is_empty()
        || trimmed.ends_with('|')
        || trimmed.ends_with(';')
        || trimmed.ends_with("&&")
        || trimmed.ends_with("||")
}

fn complete_commands(helper: &TtyHelper, context: &CompletionContext, prefix: &str) -> Vec<Pair> {
    let mut commands = BUILTINS
        .iter()
        .map(|command| (*command).to_owned())
        .collect::<Vec<_>>();
    if context.execute_allowed {
        commands.extend(path_commands(helper, &context.path));
    }
    commands
        .into_iter()
        .filter(|command| command.starts_with(prefix))
        .map(|command| Pair {
            display: command.clone(),
            replacement: command,
        })
        .collect()
}

fn path_commands(helper: &TtyHelper, path: &str) -> Vec<String> {
    let mut cache = helper
        .command_cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.path == path {
        return cache.commands.clone();
    }
    let mut commands = env::split_paths(path)
        .flat_map(|directory| fs::read_dir(directory).into_iter().flatten().flatten())
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
            entry.file_name().into_string().ok()
        })
        .collect::<Vec<_>>();
    commands.sort();
    commands.dedup();
    cache.path = path.to_owned();
    cache.commands.clone_from(&commands);
    commands
}

fn complete_environment(names: &BTreeSet<String>, prefix: &str) -> Vec<Pair> {
    let braced = prefix.starts_with("${");
    let partial = prefix
        .trim_start_matches("${")
        .trim_start_matches('$')
        .trim_end_matches('}');
    names
        .iter()
        .filter(|name| name.starts_with(partial))
        .map(|name| {
            let replacement = if braced {
                format!("${{{name}}}")
            } else {
                format!("${name}")
            };
            Pair {
                display: replacement.clone(),
                replacement,
            }
        })
        .collect()
}

fn complete_paths(context: &CompletionContext, prefix: &str) -> Vec<Pair> {
    let (directory_prefix, name_prefix) = match prefix.rsplit_once('/') {
        Some((directory, name)) => (format!("{directory}/"), name),
        None => (String::new(), prefix),
    };
    let directory = if directory_prefix.is_empty() {
        context.cwd.clone()
    } else {
        let path = PathBuf::from(&directory_prefix);
        if path.is_absolute() {
            path
        } else {
            context.cwd.join(path)
        }
    };
    let include_hidden = name_prefix.starts_with('.');
    let Ok(entries) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if (!include_hidden && name.starts_with('.')) || !name.starts_with(name_prefix) {
                return None;
            }
            let path = entry.path();
            if let Some(root) = &context.managed_root {
                let Ok(canonical) = path.canonicalize() else {
                    return None;
                };
                if !canonical.starts_with(root) {
                    return None;
                }
            }
            let suffix = if path.is_dir() { "/" } else { "" };
            let display = format!("{directory_prefix}{name}{suffix}");
            Some(Pair {
                display: display.clone(),
                replacement: escape_path(&display),
            })
        })
        .collect()
}

fn escape_path(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for character in path.chars() {
        if matches!(character, ' ' | '\\') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn highlight_shell(line: &str) -> String {
    let mut output = String::with_capacity(line.len() + 64);
    let mut index = 0;
    let mut command_position = true;
    let mut command_name = String::new();
    let mut expect_path = false;
    while index < line.len() {
        let rest = &line[index..];
        let character = rest.chars().next().expect("non-empty remainder");
        if character.is_whitespace() {
            output.push(character);
            index += character.len_utf8();
            continue;
        }
        if let Some((operator, width, connector)) = operator_at(rest) {
            output.push_str(&paint(
                operator,
                if width == 1 && operator == ";" || connector {
                    "\x1b[1;36m"
                } else {
                    "\x1b[1;33m"
                },
            ));
            index += width;
            if connector {
                command_position = true;
                command_name.clear();
                expect_path = false;
            } else {
                expect_path = true;
            }
            continue;
        }
        if matches!(character, '\'' | '"') {
            let quote = character;
            let start = index;
            index += quote.len_utf8();
            let mut escaped = false;
            let mut closed = false;
            while index < line.len() {
                let current = line[index..].chars().next().expect("character");
                index += current.len_utf8();
                if current == quote && !escaped {
                    closed = true;
                    break;
                }
                escaped = current == '\\' && !escaped;
                if current != '\\' {
                    escaped = false;
                }
            }
            output.push_str(&paint(
                &line[start..index],
                if closed { "\x1b[33m" } else { "\x1b[1;31m" },
            ));
            command_position = false;
            expect_path = false;
            continue;
        }

        let start = index;
        while index < line.len() {
            let current = line[index..].chars().next().expect("character");
            if current.is_whitespace() || operator_at(&line[index..]).is_some() {
                break;
            }
            index += current.len_utf8();
        }
        let word = &line[start..index];
        if word.starts_with('$') {
            output.push_str(&paint(word, "\x1b[35m"));
        } else if expect_path {
            output.push_str(&paint(word, "\x1b[33m"));
        } else if command_position {
            command_name = word.to_owned();
            output.push_str(&paint(
                word,
                if BUILTINS.contains(&word) {
                    "\x1b[1;32m"
                } else {
                    "\x1b[1;34m"
                },
            ));
            command_position = false;
        } else if command_name == "cd" {
            output.push_str(&paint(word, "\x1b[33m"));
        } else {
            output.push_str(word);
        }
        expect_path = false;
    }
    output
}

fn operator_at(input: &str) -> Option<(&str, usize, bool)> {
    for (operator, connector) in [
        ("2>&1", false),
        ("2>>", false),
        ("&&", true),
        ("||", true),
        ("2>", false),
        (">>", false),
        ("|", true),
        (";", true),
        (">", false),
        ("<", false),
    ] {
        if input.starts_with(operator) {
            return Some((operator, operator.len(), connector));
        }
    }
    None
}

fn paint(text: &str, code: &str) -> String {
    format!("{code}{text}\x1b[0m")
}

#[cfg(test)]
mod tests {
    use super::{
        CompletionContext, TtyHelper, complete_commands, complete_environment, highlight_shell,
    };
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Mutex;

    #[test]
    fn highlights_shell_operators_and_builtins() {
        let highlighted = highlight_shell("cd src && printf '$HOME' | cat");
        assert!(highlighted.contains("\x1b[1;32mcd\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;36m&&\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;36m|\x1b[0m"));
        assert!(highlighted.contains("\x1b[33m'$HOME'\x1b[0m"));
    }

    #[test]
    fn completes_environment_names_without_values() {
        let names = BTreeSet::from(["HOME".to_owned(), "HOSTNAME".to_owned()]);
        let candidates = complete_environment(&names, "$HO");
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].replacement, "$HOME");
    }

    #[test]
    fn color_respects_no_color_and_dumb_terminal() {
        assert!(!super::color_enabled_for(true, Some("xterm-256color")));
        assert!(!super::color_enabled_for(false, Some("dumb")));
        assert!(super::color_enabled_for(false, Some("xterm-256color")));
    }

    #[test]
    fn completes_supported_builtins() {
        let context = CompletionContext {
            cwd: PathBuf::from("."),
            path: String::new(),
            environment_names: BTreeSet::new(),
            managed_root: None,
            execute_allowed: false,
        };
        let helper = TtyHelper {
            context: Mutex::new(context.clone()),
            command_cache: Mutex::default(),
            color: false,
        };
        let candidates = complete_commands(&helper, &context, "pw");
        assert_eq!(candidates[0].replacement, "pwd");
    }

    #[test]
    fn path_completion_skips_managed_escape() {
        let directory =
            std::env::temp_dir().join(format!("oshell-tty-completion-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("completion directory");
        std::fs::write(directory.join("inside.txt"), "").expect("inside fixture");
        let context = CompletionContext {
            cwd: directory.clone(),
            path: String::new(),
            environment_names: BTreeSet::new(),
            managed_root: Some(PathBuf::from("/definitely/not/this/path")),
            execute_allowed: false,
        };
        let candidates = super::complete_paths(&context, "in");
        assert!(candidates.is_empty());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn path_completion_handles_large_directory_within_budget() {
        let directory =
            std::env::temp_dir().join(format!("oshell-tty-large-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("large completion directory");
        for index in 0..2_000 {
            std::fs::write(directory.join(format!("file-{index:04}.txt")), "")
                .expect("completion fixture");
        }
        let context = CompletionContext {
            cwd: directory.clone(),
            path: String::new(),
            environment_names: BTreeSet::new(),
            managed_root: None,
            execute_allowed: false,
        };
        let started = std::time::Instant::now();
        let candidates = super::complete_paths(&context, "file-1");
        assert_eq!(candidates.len(), 1_000);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(1),
            "path completion took {:?}",
            started.elapsed()
        );
        let _ = std::fs::remove_dir_all(directory);
    }
}
