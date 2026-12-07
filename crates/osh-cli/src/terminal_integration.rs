use std::{
    io::{self, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use signal_hook::{consts::SIGWINCH, iterator::Signals};

#[derive(Clone, Default)]
pub struct PromptRepaintState {
    inner: Arc<PromptRepaintInner>,
}

#[derive(Default)]
struct PromptRepaintInner {
    prompt: Mutex<String>,
    empty: AtomicBool,
}

impl PromptRepaintState {
    pub fn set_prompt(&self, prompt: impl Into<String>) {
        *self
            .inner
            .prompt
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = prompt.into();
    }

    pub fn set_empty(&self, empty: bool) {
        self.inner.empty.store(empty, Ordering::Relaxed);
    }
}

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

pub fn start_sigwinch_repainter(state: PromptRepaintState) -> io::Result<()> {
    let mut signals = Signals::new([SIGWINCH])?;
    thread::spawn(move || {
        for _ in signals.forever() {
            thread::sleep(Duration::from_millis(50));
            if !state.inner.empty.load(Ordering::Relaxed) {
                continue;
            }
            let prompt = state
                .inner
                .prompt
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .to_owned();
            if let Some(sequence) = repaint_sequence(&prompt) {
                let _ = emit(sequence.as_bytes());
            }
        }
    });
    Ok(())
}

fn repaint_sequence(prompt: &str) -> Option<String> {
    if prompt.is_empty() {
        return None;
    }
    let previous_rows = prompt.bytes().filter(|byte| *byte == b'\n').count();
    let mut sequence = String::new();
    for row in 0..=previous_rows {
        sequence.push('\r');
        sequence.push_str("\x1b[2K");
        if row < previous_rows {
            sequence.push_str("\x1b[1A");
        }
    }
    sequence.push_str(prompt);
    Some(sequence)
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

    use super::{PromptRepaintState, prompt, repaint_sequence, title_sequence};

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

    #[test]
    fn repaint_state_tracks_prompt_and_empty_input() {
        let state = PromptRepaintState::default();
        state.set_prompt("prompt");
        state.set_empty(true);

        assert_eq!(
            *state
                .inner
                .prompt
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            "prompt"
        );
        assert!(state.inner.empty.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn repaint_clears_and_redraws_every_prompt_row() {
        assert_eq!(
            repaint_sequence("~ \u{276f} ").as_deref(),
            Some("\r\x1b[2K~ \u{276f} ")
        );
        assert_eq!(
            repaint_sequence("~/project main\n\u{276f} ").as_deref(),
            Some("\r\x1b[2K\x1b[1A\r\x1b[2K~/project main\n\u{276f} ")
        );
        assert_eq!(repaint_sequence(""), None);
    }
}
