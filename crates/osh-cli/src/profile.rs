use osh_protocol::{Program, StageCommand, StageRedirects};

#[must_use]
pub fn is_terminal_command(program: &Program) -> bool {
    let [statement] = program.statements.as_slice() else {
        return false;
    };
    !statement.pipeline.stages.is_empty()
        && statement.pipeline.stages.iter().all(|stage| {
            matches!(stage.command, StageCommand::External(_))
                && stage.redirects == StageRedirects::default()
        })
}

#[cfg(test)]
mod tests {
    use super::is_terminal_command;
    use osh_parser::parse_posix;

    #[test]
    fn standalone_external_commands_use_the_terminal_profile() {
        for source in ["vim README.md", "npm install", "/bin/ls -la"] {
            let program = parse_posix(source).expect("parse terminal command");
            assert!(is_terminal_command(&program), "{source}");
        }
    }

    #[test]
    fn terminal_pipelines_run_without_command_allowlists() {
        for source in ["printf hi | wc -c", "vim README.md | cat"] {
            let program = parse_posix(source).expect("parse terminal pipeline");
            assert!(is_terminal_command(&program), "{source}");
        }
    }

    #[test]
    fn builtins_redirections_and_sequences_stay_captured() {
        for source in ["pwd", "ls > files.txt", "ls; pwd", "printf hi | cat > out"] {
            let program = parse_posix(source).expect("parse captured command");
            assert!(!is_terminal_command(&program), "{source}");
        }
    }
}
