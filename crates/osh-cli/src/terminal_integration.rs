use std::{
    io::{self, Write},
    path::Path,
};

pub fn prompt(prompt: String) -> String {
    format!("\x1b]133;A\x07{prompt}\x1b]133;B\x07")
}

pub fn command_started() -> io::Result<()> {
    emit(b"\x1b]133;C\x07")
}

pub fn command_finished(exit_code: u8) -> io::Result<()> {
    emit(format!("\x1b]133;D;{exit_code}\x07").as_bytes())
}

pub fn set_directory_title(cwd: &Path) -> io::Result<()> {
    emit(title_sequence(cwd).as_bytes())
}

fn title_sequence(cwd: &Path) -> String {
    let title = cwd
        .display()
        .to_string()
        .chars()
        .map(|character| {
            if character.is_control() {
                '?'
            } else {
                character
            }
        })
        .collect::<String>();
    format!("\x1b]2;{title}\x07")
}

fn emit(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{prompt, title_sequence};

    #[test]
    fn wraps_prompt_with_semantic_markers() {
        assert_eq!(
            prompt("~ ❯ ".to_owned()),
            "\x1b]133;A\x07~ ❯ \x1b]133;B\x07"
        );
    }

    #[test]
    fn directory_title_uses_cwd_and_sanitizes_controls() {
        assert_eq!(
            title_sequence(Path::new("/tmp/project")),
            "\x1b]2;/tmp/project\x07"
        );
        assert_eq!(
            title_sequence(Path::new("/tmp/bad\u{7}path")),
            "\x1b]2;/tmp/bad?path\x07"
        );
    }
}
