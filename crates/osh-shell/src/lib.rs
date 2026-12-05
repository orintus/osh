use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use osh_protocol::{ExecutionResult, ProcessController, RequestId, SessionId};
use thiserror::Error;
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(u64);

impl JobId {
    #[must_use]
    pub fn number(self) -> u64 {
        self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "%{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Running,
    Stopped,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobInfo {
    pub id: JobId,
    pub command: String,
    pub state: JobState,
    pub pid: Option<u32>,
    pub process_group: Option<u32>,
    pub started_at_ms: u64,
    pub exit_code: Option<u8>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum JobError {
    #[error("unknown job `{0}`")]
    UnknownJob(JobId),
    #[error("job table lock is poisoned")]
    Poisoned,
}

#[derive(Clone)]
pub struct JobManager {
    inner: Arc<Mutex<JobTable>>,
    process_controller: Option<Arc<dyn ProcessController>>,
}

impl JobManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(JobTable {
                next_id: 1,
                jobs: BTreeMap::new(),
            })),
            process_controller: None,
        }
    }

    #[must_use]
    pub fn with_process_controller(process_controller: Arc<dyn ProcessController>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(JobTable {
                next_id: 1,
                jobs: BTreeMap::new(),
            })),
            process_controller: Some(process_controller),
        }
    }

    pub fn spawn<F>(
        &self,
        command: impl Into<String>,
        session_id: SessionId,
        request_id: RequestId,
        task: F,
    ) -> JobId
    where
        F: Future<Output = ExecutionResult> + Send + 'static,
    {
        let (completion_tx, completion) = watch::channel(None);
        let id = {
            let mut table = self.lock();
            let id = JobId(table.next_id);
            table.next_id = table.next_id.saturating_add(1);
            table.jobs.insert(
                id,
                Job {
                    session_id,
                    request_id,
                    command: command.into(),
                    state: JobState::Running,
                    started_at_ms: unix_time_ms(),
                    exit_code: None,
                    completion,
                },
            );
            id
        };
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let result = task.await;
            if let Ok(mut table) = inner.lock()
                && let Some(job) = table.jobs.get_mut(&id)
            {
                job.state = JobState::Done;
                job.exit_code = Some(result.exit_code);
            }
            let _ = completion_tx.send(Some(result));
        });
        id
    }

    pub fn list(&self) -> Vec<JobInfo> {
        let table = self.lock();
        table
            .jobs
            .iter()
            .map(|(id, job)| {
                let process = self.process_for(job);
                JobInfo {
                    id: *id,
                    command: job.command.clone(),
                    state: job.state,
                    pid: process.as_ref().map(|process| process.pid),
                    process_group: process.as_ref().map(|process| process.process_group),
                    started_at_ms: job.started_at_ms,
                    exit_code: job.exit_code,
                }
            })
            .collect()
    }

    pub fn inspect(&self, id: JobId) -> Result<JobInfo, JobError> {
        let table = self.lock();
        let job = table.jobs.get(&id).ok_or(JobError::UnknownJob(id))?;
        let process = self.process_for(job);
        Ok(JobInfo {
            id,
            command: job.command.clone(),
            state: job.state,
            pid: process.as_ref().map(|process| process.pid),
            process_group: process.as_ref().map(|process| process.process_group),
            started_at_ms: job.started_at_ms,
            exit_code: job.exit_code,
        })
    }

    pub async fn wait(&self, id: JobId) -> Result<ExecutionResult, JobError> {
        let mut completion = {
            let table = self.lock();
            table
                .jobs
                .get(&id)
                .ok_or(JobError::UnknownJob(id))?
                .completion
                .clone()
        };
        let result = loop {
            if let Some(result) = completion.borrow().clone() {
                break result;
            }
            completion
                .changed()
                .await
                .map_err(|_| JobError::UnknownJob(id))?;
        };
        self.lock().jobs.remove(&id);
        Ok(result)
    }

    pub async fn wait_all(&self) -> Vec<(JobId, ExecutionResult)> {
        let ids = self.lock().jobs.keys().copied().collect::<Vec<_>>();
        let mut results = Vec::with_capacity(ids.len());
        for id in ids {
            if let Ok(result) = self.wait(id).await {
                results.push((id, result));
            }
        }
        results
    }

    pub fn disown(&self, id: JobId) -> Result<JobInfo, JobError> {
        let info = self.inspect(id)?;
        self.lock()
            .jobs
            .remove(&id)
            .ok_or(JobError::UnknownJob(id))?;
        Ok(info)
    }

    fn process_for(&self, job: &Job) -> Option<osh_protocol::ProcessInfo> {
        self.process_controller
            .as_ref()?
            .list(&job.session_id)
            .into_iter()
            .find(|process| process.request_id == job.request_id)
    }

    fn lock(&self) -> MutexGuard<'_, JobTable> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for JobManager {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for JobManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JobManager")
            .field("list", &self.list())
            .finish_non_exhaustive()
    }
}

struct JobTable {
    next_id: u64,
    jobs: BTreeMap<JobId, Job>,
}

struct Job {
    session_id: SessionId,
    request_id: RequestId,
    command: String,
    state: JobState,
    started_at_ms: u64,
    exit_code: Option<u8>,
    completion: watch::Receiver<Option<ExecutionResult>>,
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use osh_protocol::{ExecutionResult, OutputCapture, RequestId, SessionId};
    use tokio::sync::Notify;

    use super::{JobError, JobManager, JobState};

    #[tokio::test]
    async fn assigns_ids_and_reports_completion() {
        let jobs = JobManager::new();
        let id = jobs.spawn(
            "printf first",
            SessionId::new("test-session"),
            RequestId::new("test-request"),
            async { execution_result(7) },
        );

        assert_eq!(id.to_string(), "%1");
        assert_eq!(jobs.inspect(id).expect("new job").state, JobState::Running);

        let result = jobs.wait(id).await.expect("completed job");
        assert_eq!(result.exit_code, 7);
        assert_eq!(jobs.inspect(id), Err(JobError::UnknownJob(id)));
    }

    #[tokio::test]
    async fn disown_removes_tracking_without_stopping_the_task() {
        let jobs = JobManager::new();
        let completed = std::sync::Arc::new(Notify::new());
        let task_completed = completed.clone();
        let id = jobs.spawn(
            "slow background command",
            SessionId::new("test-session"),
            RequestId::new("test-request"),
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                task_completed.notify_one();
                execution_result(0)
            },
        );

        let info = jobs.disown(id).expect("disowned job");
        assert_eq!(info.command, "slow background command");
        assert_eq!(jobs.inspect(id), Err(JobError::UnknownJob(id)));
        tokio::time::timeout(std::time::Duration::from_secs(1), completed.notified())
            .await
            .expect("disowned task continues");
    }

    #[tokio::test]
    async fn wait_all_drains_every_tracked_job() {
        let jobs = JobManager::new();
        for exit_code in [0, 2] {
            jobs.spawn(
                format!("command {exit_code}"),
                SessionId::new("test-session"),
                RequestId::new(format!("request-{exit_code}")),
                async move { execution_result(exit_code) },
            );
        }

        let results = jobs.wait_all().await;

        assert_eq!(results.len(), 2);
        assert_eq!(
            results
                .iter()
                .map(|(_, result)| result.exit_code)
                .collect::<Vec<_>>(),
            [0, 2]
        );
        assert!(jobs.list().is_empty());
    }

    fn execution_result(exit_code: u8) -> ExecutionResult {
        ExecutionResult {
            protocol_version: osh_protocol::PROTOCOL_VERSION,
            session_id: None,
            request_id: None,
            ok: exit_code == 0,
            exit_code,
            cwd: PathBuf::from("/"),
            duration_ms: 0,
            stdout: OutputCapture::empty(),
            stderr: OutputCapture::empty(),
            data: None,
            failure: None,
            hint: None,
        }
    }
}
