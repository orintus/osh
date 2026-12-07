use std::io::{self, Write};

pub fn prompt(prompt: String) -> String {
    format!("\x1b]133;A\x07{prompt}\x1b]133;B\x07")
}

pub fn command_started() -> io::Result<()> {
    emit(b"\x1b]133;C\x07")
}

pub fn command_finished(exit_code: u8) -> io::Result<()> {
    emit(format!("\x1b]133;D;{exit_code}\x07").as_bytes())
}

fn emit(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()
}

#[cfg(test)]
mod tests {
    use super::prompt;

    #[test]
    fn wraps_prompt_with_semantic_markers() {
        assert_eq!(
            prompt("~ ❯ ".to_owned()),
            "\x1b]133;A\x07~ ❯ \x1b]133;B\x07"
        );
    }
}
