use std::io::{self, IsTerminal};
use std::sync::{Arc, atomic::AtomicBool};

use nix::{
    errno::Errno,
    sys::signal::{SigSet, SigmaskHow, Signal, pthread_sigmask},
    unistd::{Pid, getpgrp, getpid, setpgid, tcgetpgrp, tcsetpgrp},
};
use signal_hook::{
    consts::{SIGTSTP, SIGTTIN, SIGTTOU},
    flag,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TerminalControlError {
    #[error("stdin is not a controlling terminal")]
    NotTerminal,
    #[error("terminal job control failed: {0}")]
    Io(#[from] io::Error),
    #[error("terminal job control failed: {0}")]
    Nix(#[from] nix::errno::Errno),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalControl {
    shell_group: Pid,
}

impl TerminalControl {
    pub fn initialize() -> Result<Self, TerminalControlError> {
        if !io::stdin().is_terminal() {
            return Err(TerminalControlError::NotTerminal);
        }

        let pid = getpid();
        if getpgrp() != pid {
            setpgid(pid, pid)?;
        }
        ignore_signal(SIGTTIN)?;
        ignore_signal(SIGTTOU)?;
        ignore_signal(SIGTSTP)?;

        let control = Self {
            shell_group: getpgrp(),
        };
        control.reclaim()?;
        Ok(control)
    }

    pub fn current() -> Result<Self, TerminalControlError> {
        if !io::stdin().is_terminal() {
            return Err(TerminalControlError::NotTerminal);
        }
        Ok(Self {
            shell_group: tcgetpgrp(io::stdin())?,
        })
    }

    #[must_use]
    pub fn shell_group(self) -> Pid {
        self.shell_group
    }

    pub fn reclaim(self) -> Result<(), TerminalControlError> {
        set_foreground(self.shell_group)
    }

    pub fn foreground(
        self,
        process_group: u32,
    ) -> Result<TerminalForeground, TerminalControlError> {
        let process_group = Pid::from_raw(i32::try_from(process_group).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "process group is out of range")
        })?);
        set_foreground(process_group)?;
        Ok(TerminalForeground {
            shell_group: self.shell_group,
        })
    }

    pub fn foreground_group() -> Result<u32, TerminalControlError> {
        let group = tcgetpgrp(io::stdin())?;
        u32::try_from(group.as_raw()).map_err(|_| {
            TerminalControlError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "foreground process group is out of range",
            ))
        })
    }
}

pub struct TerminalForeground {
    shell_group: Pid,
}

impl Drop for TerminalForeground {
    fn drop(&mut self) {
        let _ = set_foreground(self.shell_group);
    }
}

fn ignore_signal(signal_kind: i32) -> Result<(), TerminalControlError> {
    flag::register(signal_kind, Arc::new(AtomicBool::new(false)))?;
    Ok(())
}

fn set_foreground(process_group: Pid) -> Result<(), TerminalControlError> {
    let mut block = SigSet::empty();
    block.add(Signal::SIGTTOU);
    let mut previous = SigSet::empty();
    pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&block), Some(&mut previous))?;
    let result = match tcsetpgrp(io::stdin(), process_group) {
        Ok(()) | Err(Errno::ESRCH) => Ok(()),
        Err(error) => Err(TerminalControlError::Nix(error)),
    };
    pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&previous), None)?;
    result
}

#[cfg(test)]
mod tests {
    use super::{TerminalControl, TerminalControlError};

    #[test]
    fn initialization_fails_cleanly_without_a_terminal() {
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return;
        }
        assert!(matches!(
            TerminalControl::initialize(),
            Err(TerminalControlError::NotTerminal)
        ));
    }
}
