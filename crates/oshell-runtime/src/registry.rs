use std::{
    collections::BTreeMap,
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
    unistd::Pid,
};
use oshell_protocol::{
    BoxFuture, ProcessControlError, ProcessController, ProcessHandle, ProcessInfo,
    ProcessKillResult, ProcessState, RequestId, SessionId,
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
        let handle = ProcessHandle::generated(self.next_handle.fetch_add(1, Ordering::Relaxed));
        let info = ProcessInfo {
            handle: handle.clone(),
            session_id,
            request_id,
            pid,
            process_group: pid,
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
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}
