use std::{
    collections::BTreeMap,
    fmt,
    future::Future,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use osh_protocol::{
    Cancellation, ExecutionFailure, ExecutionResult, OutputCapture, ProcessController,
    ProcessSignal, ProcessWaitOutcome, Program, RequestId, SessionId,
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
    pub interactive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobKillResult {
    pub signal: String,
    pub processes_signaled: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobTransition {
    Stopped,
    Finished(Box<ExecutionResult>),
}

#[derive(Debug, Clone)]
pub struct JobSpec {
    pub command: String,
    pub session_id: SessionId,
    pub request_id: RequestId,
    pub cancellation: Cancellation,
    pub cwd: PathBuf,
    pub interactive: bool,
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
    #[error("job `{0}` is stopped")]
    Stopped(JobId),
    #[error("job `{0}` is not resumable in the foreground")]
    ForegroundUnsupported(JobId),
    #[error("job `{0}` has not started a process yet")]
    NotStarted(JobId),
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
                disowned: BTreeMap::new(),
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
                disowned: BTreeMap::new(),
            })),
            process_controller: Some(process_controller),
        }
    }

    pub fn spawn<F>(&self, spec: JobSpec, task: F) -> JobId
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
                    session_id: spec.session_id,
                    request_id: spec.request_id,
                    command: spec.command,
                    state: JobState::Running,
                    started_at_ms: unix_time_ms(),
                    exit_code: None,
                    cwd: spec.cwd,
                    interactive: spec.interactive,
                    task_active: true,
                    cancellation: spec.cancellation,
                    completion_tx: completion_tx.clone(),
                    completion,
                },
            );
            id
        };
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let result = task.await;
            let stopped = is_stopped_result(&result);
            if let Ok(mut table) = inner.lock()
                && let Some(job) = table.jobs.get_mut(&id)
            {
                job.state = if stopped {
                    JobState::Stopped
                } else {
                    JobState::Done
                };
                job.exit_code = Some(result.exit_code);
                job.task_active = false;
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
                    interactive: job.interactive,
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
            interactive: job.interactive,
        })
    }

    pub async fn wait(&self, id: JobId) -> Result<ExecutionResult, JobError> {
        match self.wait_transition(id).await? {
            JobTransition::Finished(result) => Ok(*result),
            JobTransition::Stopped => Err(JobError::Stopped(id)),
        }
    }

    pub async fn wait_transition(&self, id: JobId) -> Result<JobTransition, JobError> {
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
        if is_stopped_result(&result) {
            return Ok(JobTransition::Stopped);
        }
        self.lock().jobs.remove(&id);
        Ok(JobTransition::Finished(Box::new(result)))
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

    pub async fn disown(&self, id: JobId) -> Result<JobInfo, JobError> {
        let info = self.inspect(id)?;
        if self.process_controller.is_some()
            && info.state != JobState::Done
            && info.process_group.is_none()
        {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                let current = self.inspect(id)?;
                if current.state == JobState::Done || current.process_group.is_some() {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(JobError::NotStarted(id));
                }
            }
        }
        let mut table = self.lock();
        let job = table.jobs.remove(&id).ok_or(JobError::UnknownJob(id))?;
        table.disowned.insert(id, job);
        Ok(info)
    }

    pub async fn shutdown(&self) {
        let (jobs, controller) = {
            let table = self.lock();
            (
                table.jobs.values().cloned().collect::<Vec<_>>(),
                self.process_controller.clone(),
            )
        };
        for job in &jobs {
            if let Some(controller) = &controller {
                for process in controller
                    .list(&job.session_id)
                    .into_iter()
                    .filter(|process| process.request_id == job.request_id)
                {
                    let _ = controller
                        .kill(&job.session_id, &process.handle, true)
                        .await;
                }
            } else {
                job.cancellation.cancel();
            }
        }
        if let Some(controller) = controller {
            for job in &jobs {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    controller.wait_request(&job.session_id, &job.request_id),
                )
                .await;
            }
        }
        let mut table = self.lock();
        table.jobs.clear();
        table.disowned.clear();
    }

    pub fn adopt_stopped(&self, spec: JobSpec) -> JobId {
        let (completion_tx, completion) = watch::channel(Some(stopped_result(
            &spec.session_id,
            &spec.request_id,
            &spec.cwd,
        )));
        let mut table = self.lock();
        let id = JobId(table.next_id);
        table.next_id = table.next_id.saturating_add(1);
        table.jobs.insert(
            id,
            Job {
                session_id: spec.session_id,
                request_id: spec.request_id,
                command: spec.command,
                state: JobState::Stopped,
                started_at_ms: unix_time_ms(),
                exit_code: Some(148),
                cwd: spec.cwd,
                interactive: true,
                task_active: false,
                cancellation: spec.cancellation,
                completion_tx,
                completion,
            },
        );
        id
    }

    pub async fn resume(&self, id: JobId) -> Result<(), JobError> {
        let (session_id, request_id, cwd, state, task_active, completion_tx) = {
            let table = self.lock();
            let job = table.jobs.get(&id).ok_or(JobError::UnknownJob(id))?;
            (
                job.session_id.clone(),
                job.request_id.clone(),
                job.cwd.clone(),
                job.state,
                job.task_active,
                job.completion_tx.clone(),
            )
        };
        if state == JobState::Done {
            return Err(JobError::AlreadyFinished(id));
        }
        if state == JobState::Running {
            return Ok(());
        }
        let controller = self
            .process_controller
            .as_ref()
            .ok_or(JobError::ProcessControlUnavailable)?
            .clone();
        controller
            .send_signal(&session_id, &request_id, ProcessSignal::Continue)
            .await
            .map_err(|error| {
                JobError::ProcessControl(format!("{}: {}", error.code, error.message))
            })?;
        {
            let mut table = self.lock();
            let job = table.jobs.get_mut(&id).ok_or(JobError::UnknownJob(id))?;
            job.state = JobState::Running;
            job.exit_code = None;
        }
        let _ = completion_tx.send(None);
        if !task_active {
            self.spawn_waiter(id, session_id, request_id, cwd, completion_tx, controller);
        }
        Ok(())
    }

    pub async fn kill(&self, id: JobId, force: bool) -> Result<JobKillResult, JobError> {
        self.signal(
            id,
            if force {
                ProcessSignal::Kill
            } else {
                ProcessSignal::Terminate
            },
        )
        .await
    }

    pub async fn signal(
        &self,
        id: JobId,
        signal: ProcessSignal,
    ) -> Result<JobKillResult, JobError> {
        let (session_id, request_id, cancellation, state, task_active, cwd, completion_tx) = {
            let table = self.lock();
            let job = table.jobs.get(&id).ok_or(JobError::UnknownJob(id))?;
            (
                job.session_id.clone(),
                job.request_id.clone(),
                job.cancellation.clone(),
                job.state,
                job.task_active,
                job.cwd.clone(),
                job.completion_tx.clone(),
            )
        };
        if state == JobState::Done {
            return Err(JobError::AlreadyFinished(id));
        }
        if signal == ProcessSignal::Continue {
            self.resume(id).await?;
            return Ok(JobKillResult {
                signal: signal.to_string(),
                processes_signaled: 0,
            });
        }
        let Some(controller) = &self.process_controller else {
            cancellation.cancel();
            return Ok(JobKillResult {
                signal: signal.to_string(),
                processes_signaled: 0,
            });
        };
        let processes_signaled = controller
            .send_signal(&session_id, &request_id, signal)
            .await
            .map_err(|error| {
                JobError::ProcessControl(format!("{}: {}", error.code, error.message))
            })?;
        if processes_signaled == 0 {
            cancellation.cancel();
            return Ok(JobKillResult {
                signal: signal.to_string(),
                processes_signaled: 0,
            });
        }
        if signal.stops_job() {
            let mut table = self.lock();
            if let Some(job) = table.jobs.get_mut(&id) {
                job.state = JobState::Stopped;
                job.exit_code = Some(148);
            }
        }
        if signal.interrupts_job() && state == JobState::Stopped {
            let _ = controller
                .send_signal(&session_id, &request_id, ProcessSignal::Continue)
                .await;
            {
                let mut table = self.lock();
                if let Some(job) = table.jobs.get_mut(&id) {
                    job.state = JobState::Running;
                }
            }
            let _ = completion_tx.send(None);
            if !task_active {
                self.spawn_waiter(
                    id,
                    session_id,
                    request_id,
                    cwd,
                    completion_tx,
                    controller.clone(),
                );
            }
        }
        Ok(JobKillResult {
            signal: signal.to_string(),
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

    fn spawn_waiter(
        &self,
        id: JobId,
        session_id: SessionId,
        request_id: RequestId,
        cwd: PathBuf,
        completion_tx: watch::Sender<Option<ExecutionResult>>,
        controller: Arc<dyn ProcessController>,
    ) {
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let outcome = controller.wait_request(&session_id, &request_id).await;
            let (state, exit_code, result) = match outcome {
                Ok(ProcessWaitOutcome::Exited { exit_code }) => (
                    JobState::Done,
                    Some(exit_code),
                    finished_result(&session_id, &request_id, &cwd, exit_code),
                ),
                Ok(ProcessWaitOutcome::Stopped) => (
                    JobState::Stopped,
                    Some(148),
                    stopped_result(&session_id, &request_id, &cwd),
                ),
                Err(error) => (
                    JobState::Done,
                    Some(1),
                    failed_result(&session_id, &request_id, &cwd, error),
                ),
            };
            if let Ok(mut table) = inner.lock()
                && let Some(job) = table.jobs.get_mut(&id)
            {
                job.state = state;
                job.exit_code = exit_code;
                job.task_active = false;
            }
            let _ = completion_tx.send(Some(result));
        });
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
    disowned: BTreeMap<JobId, Job>,
}

#[derive(Clone)]
struct Job {
    session_id: SessionId,
    request_id: RequestId,
    command: String,
    state: JobState,
    started_at_ms: u64,
    exit_code: Option<u8>,
    cwd: PathBuf,
    interactive: bool,
    task_active: bool,
    cancellation: Cancellation,
    completion_tx: watch::Sender<Option<ExecutionResult>>,
    completion: watch::Receiver<Option<ExecutionResult>>,
}

#[must_use]
pub fn is_stopped_result(result: &ExecutionResult) -> bool {
    result
        .failure
        .as_ref()
        .is_some_and(|failure| failure.code == "job_stopped")
}

fn stopped_result(session_id: &SessionId, request_id: &RequestId, cwd: &Path) -> ExecutionResult {
    ExecutionResult {
        protocol_version: osh_protocol::PROTOCOL_VERSION,
        session_id: Some(session_id.clone()),
        request_id: Some(request_id.clone()),
        ok: false,
        exit_code: 148,
        cwd: cwd.to_path_buf(),
        duration_ms: 0,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        data: None,
        failure: Some(
            ExecutionFailure::new("job_stopped", "command was stopped")
                .with_hint("use `jobs`, then `fg %N` or `bg %N` to continue"),
        ),
        hint: None,
    }
}

fn finished_result(
    session_id: &SessionId,
    request_id: &RequestId,
    cwd: &Path,
    exit_code: u8,
) -> ExecutionResult {
    ExecutionResult {
        protocol_version: osh_protocol::PROTOCOL_VERSION,
        session_id: Some(session_id.clone()),
        request_id: Some(request_id.clone()),
        ok: exit_code == 0,
        exit_code,
        cwd: cwd.to_path_buf(),
        duration_ms: 0,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        data: None,
        failure: None,
        hint: None,
    }
}

fn failed_result(
    session_id: &SessionId,
    request_id: &RequestId,
    cwd: &Path,
    error: osh_protocol::ProcessControlError,
) -> ExecutionResult {
    ExecutionResult {
        protocol_version: osh_protocol::PROTOCOL_VERSION,
        session_id: Some(session_id.clone()),
        request_id: Some(request_id.clone()),
        ok: false,
        exit_code: 1,
        cwd: cwd.to_path_buf(),
        duration_ms: 0,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        data: None,
        failure: Some(ExecutionFailure {
            code: error.code,
            message: error.message,
            hint: error.hint,
        }),
        hint: None,
    }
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

    use super::{JobError, JobManager, JobSpec, JobState, ProgramSegment, split_program};

    #[tokio::test]
    async fn assigns_ids_and_reports_completion() {
        let jobs = JobManager::new();
        let id = jobs.spawn(
            JobSpec {
                command: "printf first".to_owned(),
                session_id: SessionId::new("test-session"),
                request_id: RequestId::new("test-request"),
                cancellation: Cancellation::new(),
                cwd: PathBuf::from("/"),
                interactive: true,
            },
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
            JobSpec {
                command: "slow background command".to_owned(),
                session_id: SessionId::new("test-session"),
                request_id: RequestId::new("test-request"),
                cancellation: Cancellation::new(),
                cwd: PathBuf::from("/"),
                interactive: true,
            },
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                task_completed.notify_one();
                execution_result(0)
            },
        );

        let info = jobs.disown(id).await.expect("disowned job");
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
                JobSpec {
                    command: format!("command {exit_code}"),
                    session_id: SessionId::new("test-session"),
                    request_id: RequestId::new(format!("request-{exit_code}")),
                    cancellation: Cancellation::new(),
                    cwd: PathBuf::from("/"),
                    interactive: true,
                },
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
