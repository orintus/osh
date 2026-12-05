use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    str::FromStr,
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use osh_protocol::{
    Cancellation, ExecutionResult, ProcessController, Program, RequestId, SessionId,
};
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

impl FromStr for JobId {
    type Err = JobError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let number = value
            .strip_prefix('%')
            .ok_or_else(|| JobError::InvalidJobSpecifier(value.to_owned()))?
            .parse::<u64>()
            .map_err(|_| JobError::InvalidJobSpecifier(value.to_owned()))?;
        Ok(Self(number))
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobKillResult {
    pub signal: String,
    pub processes_signaled: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramSegment {
    pub program: Program,
    pub background: bool,
}

impl ProgramSegment {
    #[must_use]
    pub fn has_background(segments: &[Self]) -> bool {
        segments.iter().any(|segment| segment.background)
    }
}

pub fn split_program(program: Program) -> Vec<ProgramSegment> {
    let mut segments: Vec<ProgramSegment> = Vec::new();
    for statement in program.statements {
        match segments.last_mut() {
            Some(segment) if segment.background == statement.background => {
                segment.program.statements.push(statement);
            }
            _ => segments.push(ProgramSegment {
                background: statement.background,
                program: Program::statements(vec![statement]),
            }),
        }
    }
    segments
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum JobError {
    #[error("invalid job specifier `{0}`; expected `%N`")]
    InvalidJobSpecifier(String),
    #[error("unknown job `{0}`")]
    UnknownJob(JobId),
    #[error("job `{0}` has already finished")]
    AlreadyFinished(JobId),
    #[error("process control is unavailable")]
    ProcessControlUnavailable,
    #[error("process control failed: {0}")]
    ProcessControl(String),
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
        cancellation: Cancellation,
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
                    cancellation,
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

    pub async fn kill(&self, id: JobId, force: bool) -> Result<JobKillResult, JobError> {
        let (session_id, request_id, cancellation, state) = {
            let table = self.lock();
            let job = table.jobs.get(&id).ok_or(JobError::UnknownJob(id))?;
            (
                job.session_id.clone(),
                job.request_id.clone(),
                job.cancellation.clone(),
                job.state,
            )
        };
        if state == JobState::Done {
            return Err(JobError::AlreadyFinished(id));
        }
        let Some(controller) = &self.process_controller else {
            cancellation.cancel();
            return Ok(JobKillResult {
                signal: "cancel".to_owned(),
                processes_signaled: 0,
            });
        };
        let handles = controller
            .list(&session_id)
            .into_iter()
            .filter(|process| process.request_id == request_id)
            .map(|process| process.handle)
            .collect::<Vec<_>>();
        if handles.is_empty() {
            cancellation.cancel();
            return Ok(JobKillResult {
                signal: "cancel".to_owned(),
                processes_signaled: 0,
            });
        }
        let mut processes_signaled = 0;
        let signal = if force { "SIGKILL" } else { "SIGTERM" };
        for handle in handles {
            match controller.kill(&session_id, &handle, force).await {
                Ok(_) => processes_signaled += 1,
                Err(error) if error.code == "process_not_found" => {}
                Err(error) => {
                    return Err(JobError::ProcessControl(format!(
                        "{}: {}",
                        error.code, error.message
                    )));
                }
            }
        }
        Ok(JobKillResult {
            signal: signal.to_owned(),
            processes_signaled,
        })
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
    cancellation: Cancellation,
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

    use osh_protocol::{
        Cancellation, CommandInvocation, CommandStage, Connector, ExecutionResult, OutputCapture,
        Pipeline, RequestId, SessionId, StageCommand, StageRedirects, Statement,
    };
    use tokio::sync::Notify;

    use super::{JobError, JobManager, JobState, ProgramSegment, split_program};

    #[tokio::test]
    async fn assigns_ids_and_reports_completion() {
        let jobs = JobManager::new();
        let id = jobs.spawn(
            "printf first",
            SessionId::new("test-session"),
            RequestId::new("test-request"),
            Cancellation::new(),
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
            Cancellation::new(),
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
                Cancellation::new(),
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

    #[test]
    fn split_program_preserves_adjacent_background_lists() {
        let program = osh_protocol::Program::statements(vec![
            statement("first", false),
            statement("background-a", true),
            statement("background-b", true),
            statement("last", false),
        ]);

        let segments = split_program(program);

        assert_eq!(segments.len(), 3);
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.program.statements.len())
                .collect::<Vec<_>>(),
            [1, 2, 1]
        );
        assert!(ProgramSegment::has_background(&segments));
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

    fn statement(executable: &str, background: bool) -> Statement {
        Statement {
            pipeline: Pipeline {
                stages: vec![CommandStage {
                    command: StageCommand::External(CommandInvocation::new(executable, vec![])),
                    redirects: StageRedirects::default(),
                }],
            },
            connector: Connector::Always,
            background,
        }
    }
}
