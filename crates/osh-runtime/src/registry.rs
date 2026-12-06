use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use nix::{
    errno::Errno,
    sys::signal::{Signal, killpg},
    sys::wait::{WaitPidFlag, WaitStatus, waitpid},
    unistd::Pid,
};
use osh_protocol::{
    BoxFuture, ProcessControlError, ProcessController, ProcessHandle, ProcessInfo,
    ProcessKillResult, ProcessSignal, ProcessState, ProcessWaitOutcome, RequestId, SessionId,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessRegistryEvent {
    Started(ProcessInfo),
    Exited(ProcessInfo),
}

#[derive(Default)]
pub struct ProcessRegistry {
    next_handle: AtomicU64,
    processes: RwLock<BTreeMap<ProcessHandle, ProcessInfo>>,
    observer: Option<Arc<dyn Fn(ProcessRegistryEvent) + Send + Sync>>,
}

impl ProcessRegistry {
    #[must_use]
    pub fn with_observer(observer: Arc<dyn Fn(ProcessRegistryEvent) + Send + Sync>) -> Self {
        Self {
            next_handle: AtomicU64::new(0),
            processes: RwLock::new(BTreeMap::new()),
            observer: Some(observer),
        }
    }

    pub fn register(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        pid: u32,
        executable: String,
    ) -> ProcessHandle {
        self.register_grouped(session_id, request_id, pid, pid, executable)
    }

    pub fn register_grouped(
        &self,
        session_id: SessionId,
        request_id: RequestId,
        pid: u32,
        process_group: u32,
        executable: String,
    ) -> ProcessHandle {
        let handle = ProcessHandle::generated(self.next_handle.fetch_add(1, Ordering::Relaxed));
        let info = ProcessInfo {
            handle: handle.clone(),
            session_id,
            request_id,
            pid,
            process_group,
            executable,
            started_at_ms: unix_time_ms(),
            state: ProcessState::Running,
        };
        self.processes
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(handle.clone(), info.clone());
        if let Some(observer) = &self.observer {
            observer(ProcessRegistryEvent::Started(info));
        }
        handle
    }

    pub fn mark_request_state(&self, request_id: &RequestId, state: ProcessState) {
        let mut processes = self
            .processes
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for process in processes
            .values_mut()
            .filter(|process| &process.request_id == request_id)
        {
            process.state = state;
        }
    }

    pub fn unregister_pids(&self, request_id: &RequestId, pids: &[u32]) {
        let removed = {
            let mut processes = self
                .processes
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let handles = processes
                .iter()
                .filter_map(|(handle, process)| {
                    (&process.request_id == request_id && pids.contains(&process.pid))
                        .then_some(handle.clone())
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .filter_map(|handle| processes.remove(&handle))
                .collect::<Vec<_>>()
        };
        if let Some(observer) = &self.observer {
            for process in removed {
                observer(ProcessRegistryEvent::Exited(process));
            }
        }
    }

    pub fn unregister_request(&self, request_id: &RequestId) {
        let removed = {
            let mut processes = self
                .processes
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let handles = processes
                .iter()
                .filter_map(|(handle, process)| {
                    (&process.request_id == request_id).then_some(handle.clone())
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .filter_map(|handle| processes.remove(&handle))
                .collect::<Vec<_>>()
        };
        if let Some(observer) = &self.observer {
            for process in removed {
                observer(ProcessRegistryEvent::Exited(process));
            }
        }
    }
}

impl fmt::Debug for ProcessRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProcessRegistry")
            .field(
                "processes",
                &self
                    .processes
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            )
            .finish_non_exhaustive()
    }
}

impl ProcessController for ProcessRegistry {
    fn list(&self, session_id: &SessionId) -> Vec<ProcessInfo> {
        self.processes
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .filter(|process| &process.session_id == session_id)
            .cloned()
            .collect()
    }

    fn inspect(&self, session_id: &SessionId, handle: &ProcessHandle) -> Option<ProcessInfo> {
        self.processes
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(handle)
            .filter(|process| &process.session_id == session_id)
            .cloned()
    }

    fn kill<'a>(
        &'a self,
        session_id: &'a SessionId,
        handle: &'a ProcessHandle,
        force: bool,
    ) -> BoxFuture<'a, Result<ProcessKillResult, ProcessControlError>> {
        Box::pin(async move {
            let process = self.inspect(session_id, handle).ok_or_else(|| {
                ProcessControlError::new(
                    "process_not_found",
                    format!("process handle `{handle}` is not active in this session"),
                )
            })?;
            let signal = if force {
                Signal::SIGKILL
            } else {
                Signal::SIGTERM
            };
            let process_group = i32::try_from(process.process_group).map_err(|_| {
                ProcessControlError::new(
                    "invalid_process_group",
                    format!("process group {} is out of range", process.process_group),
                )
            })?;
            match killpg(Pid::from_raw(process_group), signal) {
                Ok(()) => Ok(ProcessKillResult {
                    handle: handle.clone(),
                    signal: if force { "SIGKILL" } else { "SIGTERM" }.to_owned(),
                }),
                Err(Errno::ESRCH) => {
                    self.unregister_request(&process.request_id);
                    Err(ProcessControlError::new(
                        "process_not_found",
                        format!("process handle `{handle}` has already exited"),
                    ))
                }
                Err(error) => Err(ProcessControlError::new(
                    "process_kill_failed",
                    format!("failed to signal process group {process_group}: {error}"),
                )),
            }
        })
    }

    fn send_signal<'a>(
        &'a self,
        session_id: &'a SessionId,
        request_id: &'a RequestId,
        signal: ProcessSignal,
    ) -> BoxFuture<'a, Result<usize, ProcessControlError>> {
        Box::pin(async move {
            let process_groups = self
                .list(session_id)
                .into_iter()
                .filter(|process| &process.request_id == request_id)
                .map(|process| process.process_group)
                .collect::<BTreeSet<_>>();
            if process_groups.is_empty() {
                return Err(ProcessControlError::new(
                    "process_not_found",
                    format!("request `{request_id}` has no active processes"),
                ));
            }
            let signal = match signal {
                ProcessSignal::Hangup => Signal::SIGHUP,
                ProcessSignal::Interrupt => Signal::SIGINT,
                ProcessSignal::Quit => Signal::SIGQUIT,
                ProcessSignal::Kill => Signal::SIGKILL,
                ProcessSignal::Terminate => Signal::SIGTERM,
                ProcessSignal::Stop => Signal::SIGSTOP,
                ProcessSignal::Continue => Signal::SIGCONT,
            };
            let mut signaled = 0;
            for process_group in process_groups {
                let process_group = i32::try_from(process_group).map_err(|_| {
                    ProcessControlError::new(
                        "invalid_process_group",
                        "process group is out of range",
                    )
                })?;
                match killpg(Pid::from_raw(process_group), signal) {
                    Ok(()) => signaled += 1,
                    Err(Errno::ESRCH) => {}
                    Err(error) => {
                        return Err(ProcessControlError::new(
                            "process_signal_failed",
                            format!("failed to signal process group {process_group}: {error}"),
                        ));
                    }
                }
            }
            if signaled == 0 {
                return Err(ProcessControlError::new(
                    "process_not_found",
                    format!("request `{request_id}` has no active processes"),
                ));
            }
            let state = match signal {
                Signal::SIGSTOP => ProcessState::Stopped,
                Signal::SIGCONT => ProcessState::Running,
                _ => ProcessState::Exiting,
            };
            self.mark_request_state(request_id, state);
            Ok(signaled)
        })
    }

    fn wait_request<'a>(
        &'a self,
        session_id: &'a SessionId,
        request_id: &'a RequestId,
    ) -> BoxFuture<'a, Result<ProcessWaitOutcome, ProcessControlError>> {
        Box::pin(async move {
            let processes = self
                .list(session_id)
                .into_iter()
                .filter(|process| &process.request_id == request_id)
                .collect::<Vec<_>>();
            let Some(last_process) = processes.last() else {
                return Err(ProcessControlError::new(
                    "process_not_found",
                    format!("request `{request_id}` has no active processes"),
                ));
            };
            let process_group = last_process.process_group;
            let last_pid = last_process.pid;
            let pids = processes
                .iter()
                .map(|process| process.pid)
                .collect::<Vec<_>>();
            let outcome = tokio::task::spawn_blocking(move || {
                wait_process_group(process_group, last_pid, pids)
            })
            .await
            .map_err(|error| {
                ProcessControlError::new("process_wait_failed", error.to_string())
            })??;
            match outcome {
                GroupWaitOutcome::Exited(exit_code) => {
                    self.unregister_request(request_id);
                    Ok(ProcessWaitOutcome::Exited { exit_code })
                }
                GroupWaitOutcome::Stopped => {
                    self.mark_request_state(request_id, ProcessState::Stopped);
                    Ok(ProcessWaitOutcome::Stopped)
                }
            }
        })
    }
}

enum GroupWaitOutcome {
    Exited(u8),
    Stopped,
}

fn wait_process_group(
    process_group: u32,
    last_pid: u32,
    mut pending: Vec<u32>,
) -> Result<GroupWaitOutcome, ProcessControlError> {
    let process_group = i32::try_from(process_group).map_err(|_| {
        ProcessControlError::new("invalid_process_group", "process group is out of range")
    })?;
    let last_pid = i32::try_from(last_pid)
        .map_err(|_| ProcessControlError::new("invalid_process", "process id is out of range"))?;
    let mut last_stage_status = None;
    let mut final_status = None;
    while !pending.is_empty() {
        let status = match waitpid(
            Pid::from_raw(-process_group),
            Some(WaitPidFlag::WUNTRACED | WaitPidFlag::WCONTINUED),
        ) {
            Ok(status) => status,
            Err(Errno::EINTR) => continue,
            Err(error) => {
                return Err(ProcessControlError::new(
                    "process_wait_failed",
                    format!("failed to wait for process group {process_group}: {error}"),
                ));
            }
        };
        match status {
            WaitStatus::Exited(pid, code) => {
                let pid = pid.as_raw();
                let code = u8::try_from(code).unwrap_or((code.rem_euclid(256)) as u8);
                if pid == last_pid {
                    last_stage_status = Some(code);
                }
                final_status = Some(code);
                pending.retain(|pending_pid| *pending_pid != pid as u32);
            }
            WaitStatus::Signaled(pid, signal, _) => {
                let pid = pid.as_raw();
                let code = u8::try_from(128 + signal as i32).unwrap_or(255);
                if pid == last_pid {
                    last_stage_status = Some(code);
                }
                final_status = Some(code);
                pending.retain(|pending_pid| *pending_pid != pid as u32);
            }
            WaitStatus::Stopped(_, _) => return Ok(GroupWaitOutcome::Stopped),
            WaitStatus::Continued(_) => {}
            _ => {}
        }
    }
    Ok(GroupWaitOutcome::Exited(
        last_stage_status.or(final_status).unwrap_or(1),
    ))
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}
