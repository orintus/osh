use osh_protocol::{Program, StageCommand, StageRedirects};

#[must_use]
pub fn is_terminal_command(program: &Program) -> bool {
    let [statement] = program.statements.as_slice() else {
        return false;
    };
    let [stage] = statement.pipeline.stages.as_slice() else {
        return false;
    };
    matches!(stage.command, StageCommand::External(_))
        && stage.redirects == StageRedirects::default()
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
    fn builtins_pipelines_and_redirections_stay_captured() {
        for source in ["pwd", "printf hi | wc -c", "ls > files.txt", "ls; pwd"] {
            let program = parse_posix(source).expect("parse captured command");
            assert!(!is_terminal_command(&program), "{source}");
        }
    }
}
