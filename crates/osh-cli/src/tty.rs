use std::{
    borrow::Cow,
    collections::BTreeSet,
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

use osh_engine::Session;
use osh_protocol::{Capability, SecurityProfile};
use rustyline::{
    Context, Helper,
    completion::{Completer, Pair},
    config::CompletionType,
    highlight::{CmdKind, Highlighter},
    hint::Hinter,
    validate::Validator,
};

use crate::{shell::ShellState, terminal_integration::PromptRepaintState};

const BUILTINS: &[&str] = &[
    "cd",
    "pwd",
    "export",
    "unset",
    "source",
    "alias",
    "abbr",
    "prompt",
    "set",
    "tx.begin",
    "tx.commit",
    "tx.preview",
    "tx.rollback",
    "jobs",
    "fg",
    "bg",
    "wait",
    "disown",
    "kill",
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

#[must_use]
pub fn prompt(cwd: &Path, last_exit: u8, color: bool, template: Option<&str>) -> String {
    let home = env::var_os("HOME").map(PathBuf::from);
    let branch = git_branch(cwd);
    if let Some(template) = template.filter(|template| !template.is_empty()) {
        return render_custom_prompt(
            template,
            cwd,
            home.as_deref(),
            branch.as_deref(),
            last_exit,
            color,
        );
    }
    prompt_with_context(cwd, home.as_deref(), branch.as_deref(), last_exit, color)
}

fn render_custom_prompt(
    template: &str,
    cwd: &Path,
    home: Option<&Path>,
    branch: Option<&str>,
    last_exit: u8,
    color: bool,
) -> String {
    let cwd = display_path(cwd, home);
    let cwd = paint_if(color, &cwd, "\x1b[36m");
    let branch = match branch {
        Some(branch) if color => paint(branch, "\x1b[35m"),
        Some(branch) => branch.to_owned(),
        None => String::new(),
    };
    let exit = last_exit.to_string();
    let exit = if color && last_exit != 0 {
        paint(&exit, "\x1b[1;31m")
    } else {
        exit
    };
    template
        .replace("{cwd}", &cwd)
        .replace("{branch}", &branch)
        .replace("{exit}", &exit)
        .replace("{user}", &env::var("USER").unwrap_or_default())
        .replace(
            "{host}",
            &env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_owned()),
        )
}

fn prompt_with_context(
    cwd: &Path,
    home: Option<&Path>,
    branch: Option<&str>,
    last_exit: u8,
    color: bool,
) -> String {
    let directory = paint_if(color, &display_path(cwd, home), "\x1b[36m");
    let exit_status = (last_exit != 0).then(|| {
        format!(
            " {}",
            paint_if(color, &format!("[{}]", last_exit), "\x1b[1;31m")
        )
    });
    let prompt_color = if last_exit == 0 {
        "\x1b[1;32m"
    } else {
        "\x1b[1;31m"
    };
    let symbol = paint_if(color, "❯", prompt_color);
    match branch {
        Some(branch) => format!(
            "{directory}  {}{}\n{symbol} ",
            paint_if(color, branch, "\x1b[35m"),
            exit_status.unwrap_or_default()
        ),
        None => format!("{directory}{} {symbol} ", exit_status.unwrap_or_default()),
    }
}

fn color_enabled_for(no_color: bool, term: Option<&str>) -> bool {
    !no_color && term != Some("dumb")
}

fn paint_if(color: bool, text: &str, code: &str) -> String {
    if color {
        paint(text, code)
    } else {
        text.to_owned()
    }
}

fn display_path(cwd: &Path, home: Option<&Path>) -> String {
    let mut displayed = cwd.display().to_string();
    if let Some(home) = home
        && let Ok(relative) = cwd.strip_prefix(home)
    {
        displayed = if relative.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", relative.display())
        };
    }
    shorten_path(&displayed, 48)
}

fn shorten_path(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return path.to_owned();
    }
    let components = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if components.len() < 3 {
        return path.to_owned();
    }
    let prefix = if path.starts_with('~') { "~" } else { "" };
    let tail = components[components.len() - 1];
    format!("{prefix}/…/{tail}")
}

fn git_branch(cwd: &Path) -> Option<String> {
    for ancestor in cwd.ancestors() {
        let dot_git = ancestor.join(".git");
        if !dot_git.exists() {
            continue;
        }
        let git_dir = if dot_git.is_dir() {
            dot_git
        } else {
            let contents = fs::read_to_string(&dot_git).ok()?;
            let relative = contents.strip_prefix("gitdir:")?.trim();
            if Path::new(relative).is_absolute() {
                PathBuf::from(relative)
            } else {
                ancestor.join(relative)
            }
        };
        let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
        let head = head.trim();
        if let Some(branch) = head.strip_prefix("ref: refs/heads/") {
            return Some(branch.to_owned());
        }
        return Some(head.chars().take(7).collect());
    }
    None
}

pub struct TtyHelper {
    context: Mutex<CompletionContext>,
    command_cache: Mutex<CommandCache>,
    history: Mutex<Vec<String>>,
    repaint_state: PromptRepaintState,
    color: bool,
}

#[derive(Clone)]
struct CompletionContext {
    cwd: PathBuf,
    path: String,
    environment_names: BTreeSet<String>,
    managed_root: Option<PathBuf>,
    execute_allowed: bool,
    aliases: BTreeSet<String>,
}

#[derive(Default)]
struct CommandCache {
    path: String,
    commands: Vec<String>,
}

impl TtyHelper {
    #[must_use]
    pub fn from_session(
        session: &Session,
        color: bool,
        shell: &ShellState,
        repaint_state: PromptRepaintState,
    ) -> Self {
        Self {
            context: Mutex::new(CompletionContext::from_session(session, shell)),
            command_cache: Mutex::new(CommandCache::default()),
            history: Mutex::new(Vec::new()),
            repaint_state,
            color,
        }
    }

    pub fn update_context(&self, session: &Session, shell: &ShellState) {
        *self
            .context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            CompletionContext::from_session(session, shell);
    }

    pub fn replace_history(&self, entries: impl IntoIterator<Item = String>) {
        *self
            .history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = entries.into_iter().collect();
    }

    pub fn append_history(&self, entry: impl Into<String>) {
        self.history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(entry.into());
    }

    fn context(&self) -> CompletionContext {
        self.context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl CompletionContext {
    fn from_session(session: &Session, shell: &ShellState) -> Self {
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
            aliases: shell.alias_names().map(str::to_owned).collect(),
        }
    }
}

impl Helper for TtyHelper {}
impl Validator for TtyHelper {}

impl Hinter for TtyHelper {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, _context: &Context<'_>) -> Option<Self::Hint> {
        self.repaint_state.set_empty(line.is_empty());
        if line.is_empty() || pos < line.len() {
            return None;
        }
        self.history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .rev()
            .find(|entry| entry.len() > line.len() && entry.starts_with(line))
            .map(|entry| entry[line.len()..].to_owned())
    }
}

impl Highlighter for TtyHelper {
    fn highlight<'l>(&self, line: &'l str, _pos: usize) -> Cow<'l, str> {
        if !self.color {
            return Cow::Borrowed(line);
        }
        Cow::Owned(highlight_shell(line, |command| {
            self.is_known_command(command)
        }))
    }

    fn highlight_char(&self, _line: &str, _pos: usize, _kind: CmdKind) -> bool {
        self.color
    }

    fn highlight_candidate<'c>(
        &self,
        candidate: &'c str,
        completion: CompletionType,
    ) -> Cow<'c, str> {
        if self.color && completion == CompletionType::List {
            Cow::Owned(paint(candidate, "\x1b[36m"))
        } else {
            Cow::Borrowed(candidate)
        }
    }

    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        if self.color {
            Cow::Owned(paint(hint, "\x1b[2m"))
        } else {
            Cow::Borrowed(hint)
        }
    }
}

impl TtyHelper {
    fn is_known_command(&self, command: &str) -> bool {
        if BUILTINS.contains(&command) {
            return true;
        }
        let context = self.context();
        if context.aliases.contains(command) {
            return true;
        }
        if command.contains('/') {
            let command = Path::new(command);
            let path = if command.is_absolute() {
                command.to_path_buf()
            } else {
                context.cwd.join(command)
            };
            return path.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            });
        }
        path_commands(self, &context.path)
            .iter()
            .any(|candidate| candidate == command)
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
    commands.extend(context.aliases.iter().cloned());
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
            let metadata = fs::metadata(entry.path()).ok()?;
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

fn highlight_shell(line: &str, is_known_command: impl Fn(&str) -> bool) -> String {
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
            output.push_str(&paint(operator, "\x1b[1;33m"));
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
                if closed { "\x1b[32m" } else { "\x1b[1;31m" },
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
        if expect_path {
            output.push_str(&paint(word, "\x1b[36m"));
        } else if command_position {
            command_name = word.to_owned();
            output.push_str(&paint(
                word,
                if is_known_command(word) {
                    "\x1b[1;32m"
                } else {
                    "\x1b[33m"
                },
            ));
            command_position = false;
        } else if command_name == "cd" || looks_like_path(word) {
            output.push_str(&paint(word, "\x1b[36m"));
        } else {
            highlight_variables(word, &mut output);
        }
        expect_path = false;
    }
    output
}

fn looks_like_path(word: &str) -> bool {
    matches!(word, "." | "..")
        || word.starts_with('/')
        || word.starts_with("./")
        || word.starts_with("../")
        || word.starts_with('~')
        || word.contains('/')
}

fn highlight_variables(word: &str, output: &mut String) {
    let mut cursor = 0;
    while let Some(relative_start) = word[cursor..].find('$') {
        let start = cursor + relative_start;
        output.push_str(&word[cursor..start]);
        let end = variable_end(word, start);
        output.push_str(&paint(&word[start..end], "\x1b[35m"));
        cursor = end;
    }
    output.push_str(&word[cursor..]);
}

fn variable_end(word: &str, start: usize) -> usize {
    let name_start = start + '$'.len_utf8();
    let Some(first) = word[name_start..].chars().next() else {
        return start + '$'.len_utf8();
    };
    if first == '{' {
        return word[name_start..]
            .find('}')
            .map_or(word.len(), |offset| name_start + offset + '}'.len_utf8());
    }
    if first.is_ascii_alphabetic() || first == '_' {
        let mut end = name_start + first.len_utf8();
        while let Some(character) = word[end..].chars().next() {
            if !(character.is_ascii_alphanumeric() || character == '_') {
                break;
            }
            end += character.len_utf8();
        }
        return end;
    }
    name_start + first.len_utf8()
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

fn paint(text: &str, code: &str) -> String {
    format!("{code}{text}\x1b[0m")
}

#[cfg(test)]
mod tests {
    use super::{
        CompletionContext, TtyHelper, complete_commands, complete_environment, git_branch,
        highlight_shell, prompt_with_context, render_custom_prompt, shorten_path,
    };
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use rustyline::{Context, highlight::Highlighter, hint::Hinter};

    #[test]
    fn highlights_shell_operators_and_builtins() {
        let highlighted = highlight_shell("cd src && printf '$HOME' | mystery", |command| {
            matches!(command, "cd" | "printf")
        });
        assert!(highlighted.contains("\x1b[1;32mcd\x1b[0m"));
        assert!(highlighted.contains("\x1b[36msrc\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;33m&&\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;32mprintf\x1b[0m"));
        assert!(highlighted.contains("\x1b[32m'$HOME'\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;33m|\x1b[0m"));
        assert!(highlighted.contains("\x1b[33mmystery\x1b[0m"));
    }

    #[test]
    fn highlights_paths_variables_redirections_and_unterminated_strings() {
        let highlighted =
            highlight_shell("printf %s src/main.rs > out.txt HOME=$HOME 'oops", |_| true);
        assert!(highlighted.contains("\x1b[36msrc/main.rs\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;33m>\x1b[0m"));
        assert!(highlighted.contains("\x1b[36mout.txt\x1b[0m"));
        assert!(highlighted.contains("HOME=\x1b[35m$HOME\x1b[0m"));
        assert!(highlighted.contains("\x1b[1;31m'oops\x1b[0m"));
    }

    #[test]
    fn renders_quiet_semantic_prompts() {
        let cwd = Path::new("/Users/alice/Orintus.ai/Osh");
        let home = Path::new("/Users/alice");
        let git = prompt_with_context(cwd, Some(home), Some("main"), 0, false);
        assert_eq!(git, "~/Orintus.ai/Osh  main\n❯ ");

        let plain = prompt_with_context(cwd, Some(home), None, 17, false);
        assert_eq!(plain, "~/Orintus.ai/Osh [17] ❯ ");
        assert!(!plain.contains('\x1b'));
    }

    #[test]
    fn prompt_uses_semantic_ansi_colors() {
        let prompt = prompt_with_context(
            Path::new("/Users/alice/code"),
            Some(Path::new("/Users/alice")),
            Some("feature"),
            1,
            true,
        );
        assert!(prompt.contains("\x1b[36m~/code\x1b[0m"));
        assert!(prompt.contains("\x1b[35mfeature\x1b[0m"));
        assert!(prompt.contains("\x1b[1;31m[1]\x1b[0m"));
        assert!(prompt.contains("\x1b[1;31m❯\x1b[0m"));
    }

    #[test]
    fn custom_prompt_expands_supported_placeholders() {
        let prompt = render_custom_prompt(
            "{user}@{host} {cwd} {branch} [{exit}] ❯ ",
            Path::new("/Users/alice/code"),
            Some(Path::new("/Users/alice")),
            Some("main"),
            7,
            false,
        );

        assert!(prompt.contains("~/code"));
        assert!(prompt.contains("main"));
        assert!(prompt.contains("[7]"));
        assert!(prompt.ends_with("❯ "));
    }

    #[test]
    fn custom_prompt_preserves_semantic_color() {
        let prompt = render_custom_prompt(
            "{cwd} {branch} [{exit}] ❯ ",
            Path::new("/Users/alice/code"),
            Some(Path::new("/Users/alice")),
            Some("main"),
            7,
            true,
        );

        assert!(prompt.contains("\x1b[36m~/code\x1b[0m"));
        assert!(prompt.contains("\x1b[35mmain\x1b[0m"));
        assert!(prompt.contains("\x1b[1;31m7\x1b[0m"));
    }

    #[test]
    fn shortens_long_paths_to_the_last_component() {
        assert_eq!(shorten_path("~/one/two/three/four", 10), "~/…/four");
        assert_eq!(shorten_path("/one/two/three", 10), "/…/three");
        assert_eq!(shorten_path("~/short", 20), "~/short");
    }

    #[test]
    fn reads_branch_heads_from_git_directories_and_worktrees() {
        let directory = test_directory("git-head");
        let git_dir = directory.join(".git");
        std::fs::create_dir_all(&git_dir).expect("git directory");
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
        assert_eq!(git_branch(&directory), Some("main".to_owned()));

        let worktree = directory.join("worktree");
        let nested_git = directory.join("nested-git");
        std::fs::create_dir_all(&worktree).expect("worktree");
        std::fs::create_dir_all(&nested_git).expect("nested git directory");
        std::fs::write(
            nested_git.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .expect("detached HEAD");
        std::fs::write(worktree.join(".git"), "gitdir: ../nested-git\n").expect("worktree gitdir");
        assert_eq!(git_branch(&worktree), Some("0123456".to_owned()));

        let _ = std::fs::remove_dir_all(directory);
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
            aliases: BTreeSet::from(["greet".to_owned()]),
        };
        let helper = TtyHelper {
            context: Mutex::new(context.clone()),
            command_cache: Mutex::default(),
            history: Mutex::new(Vec::new()),
            repaint_state: super::PromptRepaintState::default(),
            color: false,
        };
        let candidates = complete_commands(&helper, &context, "pw");
        assert_eq!(candidates[0].replacement, "pwd");
        let aliases = complete_commands(&helper, &context, "gr");
        assert!(
            aliases
                .iter()
                .any(|candidate| candidate.replacement == "greet")
        );
    }

    #[test]
    fn recognizes_configuration_directives_as_builtins() {
        for command in ["source", "alias", "abbr", "prompt", "set"] {
            assert!(
                super::BUILTINS.contains(&command),
                "{command} should be highlighted as a builtin"
            );
        }
    }

    #[test]
    fn recognizes_executables_found_in_path() {
        let directory =
            std::env::temp_dir().join(format!("osh-tty-path-command-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("command directory");
        let command = directory.join("cargo");
        std::fs::write(&command, "").expect("command fixture");
        let mut permissions = std::fs::metadata(&command)
            .expect("command metadata")
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
        std::fs::set_permissions(&command, permissions).expect("command permissions");
        let context = CompletionContext {
            cwd: directory.clone(),
            path: directory.display().to_string(),
            environment_names: BTreeSet::new(),
            managed_root: None,
            execute_allowed: true,
            aliases: BTreeSet::new(),
        };
        let helper = TtyHelper {
            context: Mutex::new(context),
            command_cache: Mutex::default(),
            history: Mutex::new(Vec::new()),
            repaint_state: super::PromptRepaintState::default(),
            color: false,
        };

        assert!(helper.is_known_command("cargo"));
        assert!(!helper.is_known_command("cargo-missing"));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn recognizes_symlinked_executables_found_in_path() {
        let directory =
            std::env::temp_dir().join(format!("osh-tty-path-symlink-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("command directory");
        let target = directory.join("rustup");
        std::fs::write(&target, "").expect("command target");
        let mut permissions = std::fs::metadata(&target)
            .expect("command metadata")
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
        std::fs::set_permissions(&target, permissions).expect("command permissions");
        std::os::unix::fs::symlink("rustup", directory.join("cargo")).expect("command symlink");
        let context = CompletionContext {
            cwd: directory.clone(),
            path: directory.display().to_string(),
            environment_names: BTreeSet::new(),
            managed_root: None,
            execute_allowed: true,
            aliases: BTreeSet::new(),
        };
        let helper = TtyHelper {
            context: Mutex::new(context),
            command_cache: Mutex::default(),
            history: Mutex::new(Vec::new()),
            repaint_state: super::PromptRepaintState::default(),
            color: false,
        };

        assert!(helper.is_known_command("cargo"));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn hints_the_suffix_of_the_latest_matching_history_entry() {
        let context = CompletionContext {
            cwd: PathBuf::from("."),
            path: String::new(),
            environment_names: BTreeSet::new(),
            managed_root: None,
            execute_allowed: false,
            aliases: BTreeSet::new(),
        };
        let helper = TtyHelper {
            context: Mutex::new(context),
            command_cache: Mutex::default(),
            history: Mutex::new(vec!["cd Orintus.ai/osh".to_owned()]),
            repaint_state: super::PromptRepaintState::default(),
            color: true,
        };
        let history = rustyline::history::DefaultHistory::new();
        let context = Context::new(&history);

        assert_eq!(
            helper.hint("cd Or", 5, &context).as_deref(),
            Some("intus.ai/osh")
        );
        assert!(helper.highlight_hint("suffix").contains("\x1b[2m"));
    }

    #[test]
    fn path_completion_skips_managed_escape() {
        let directory =
            std::env::temp_dir().join(format!("osh-tty-completion-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("completion directory");
        std::fs::write(directory.join("inside.txt"), "").expect("inside fixture");
        let context = CompletionContext {
            cwd: directory.clone(),
            path: String::new(),
            environment_names: BTreeSet::new(),
            managed_root: Some(PathBuf::from("/definitely/not/this/path")),
            execute_allowed: false,
            aliases: BTreeSet::new(),
        };
        let candidates = super::complete_paths(&context, "in");
        assert!(candidates.is_empty());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn path_completion_handles_large_directory_within_budget() {
        let directory = std::env::temp_dir().join(format!("osh-tty-large-{}", std::process::id()));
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
            aliases: BTreeSet::new(),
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

    fn test_directory(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("osh-tty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("test directory");
        directory
    }
}
