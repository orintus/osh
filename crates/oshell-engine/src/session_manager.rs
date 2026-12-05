use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use oshell_protocol::{
    Cancellation, ExecutionFailure, ExecutionRequest, ExecutionResult, OutputCapture, RequestId,
    SessionId, SessionPolicy,
};
use thiserror::Error;
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::{Engine, Session};

const DEFAULT_MAX_CONCURRENT_REQUESTS: usize = 8;
const SESSION_QUEUE_CAPACITY: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    SessionCreated {
        session_id: SessionId,
    },
    ExecutionAccepted {
        session_id: SessionId,
        request_id: RequestId,
    },
    ExecutionStarted {
        session_id: SessionId,
        request_id: RequestId,
    },
    ExecutionFinished {
        session_id: SessionId,
        request_id: RequestId,
        ok: bool,
        exit_code: u8,
    },
    ExecutionCancelled {
        session_id: SessionId,
        request_id: RequestId,
    },
    SessionClosed {
        session_id: SessionId,
    },
}

pub trait SessionEventObserver: Send + Sync {
    fn on_event(&self, event: SessionEvent);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionLifecycle {
    Active,
    Closing,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: SessionId,
    pub cwd: PathBuf,
    pub state: SessionLifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelState {
    Accepted,
    AlreadyFinished,
    UnknownRequest,
}

#[derive(Debug, Error)]
pub enum SessionManagerError {
    #[error("session `{0}` does not exist")]
    UnknownSession(SessionId),
    #[error("session `{0}` is closing or closed")]
    SessionClosed(SessionId),
    #[error("session worker stopped unexpectedly")]
    WorkerStopped,
    #[error("failed to create session: {0}")]
    Create(#[from] crate::session::SessionError),
}

#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<Inner>,
}

struct Inner {
    engine: Engine,
    sessions: RwLock<BTreeMap<SessionId, Arc<ManagedSession>>>,
    next_session: AtomicU64,
    concurrency: Arc<Semaphore>,
    observer: Option<Arc<dyn SessionEventObserver>>,
}

struct ManagedSession {
    state: RwLock<SessionLifecycle>,
    cwd: RwLock<PathBuf>,
    active: std::sync::Mutex<BTreeMap<RequestId, Cancellation>>,
    known_requests: std::sync::Mutex<BTreeSet<RequestId>>,
    submit: tokio::sync::Mutex<()>,
    queue: mpsc::Sender<ExecutionJob>,
}

enum ExecutionJob {
    Execute {
        request: Box<ExecutionRequest>,
        response: oneshot::Sender<Result<ExecutionResult, SessionManagerError>>,
    },
    Close {
        response: oneshot::Sender<Result<(), SessionManagerError>>,
    },
}

impl SessionManager {
    #[must_use]
    pub fn new(engine: Engine, max_concurrent_requests: usize) -> Self {
        Self::with_observer(engine, max_concurrent_requests, None)
    }

    #[must_use]
    pub fn with_observer(
        engine: Engine,
        max_concurrent_requests: usize,
        observer: Option<Arc<dyn SessionEventObserver>>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                engine,
                sessions: RwLock::new(BTreeMap::new()),
                next_session: AtomicU64::new(1),
                concurrency: Arc::new(Semaphore::new(max_concurrent_requests.max(1))),
                observer,
            }),
        }
    }

    #[must_use]
    pub fn with_default_concurrency(engine: Engine) -> Self {
        Self::new(engine, DEFAULT_MAX_CONCURRENT_REQUESTS)
    }

    pub async fn create(
        &self,
        cwd: impl AsRef<Path>,
        policy: SessionPolicy,
    ) -> Result<SessionId, SessionManagerError> {
        let id = SessionId::generated(self.inner.next_session.fetch_add(1, Ordering::Relaxed));
        let mut session = Session::with_policy(id.clone(), cwd, policy)?;
        if let Some(home) = std::env::var_os("HOME") {
            session.set_environment("HOME", home.to_string_lossy().into_owned());
        }
        let cwd = session.cwd().to_path_buf();
        let (queue, receiver) = mpsc::channel(SESSION_QUEUE_CAPACITY);
        let managed = Arc::new(ManagedSession {
            state: RwLock::new(SessionLifecycle::Active),
            cwd: RwLock::new(cwd),
            active: std::sync::Mutex::new(BTreeMap::new()),
            known_requests: std::sync::Mutex::new(BTreeSet::new()),
            submit: tokio::sync::Mutex::new(()),
            queue,
        });
        self.inner
            .sessions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id.clone(), managed.clone());
        tokio::spawn(session_worker(
            id.clone(),
            session,
            managed,
            receiver,
            self.inner.engine.clone(),
            self.inner.concurrency.clone(),
            self.inner.observer.clone(),
        ));
        emit(
            &self.inner.observer,
            SessionEvent::SessionCreated {
                session_id: id.clone(),
            },
        );
        Ok(id)
    }

    #[must_use]
    pub fn list(&self) -> Vec<SessionInfo> {
        self.inner
            .sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(id, managed)| SessionInfo {
                id: id.clone(),
                cwd: managed
                    .cwd
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone(),
                state: session_state(managed),
            })
            .collect()
    }

    pub fn info(&self, session_id: &SessionId) -> Option<SessionInfo> {
        let managed = self.session(session_id).ok()?;
        Some(SessionInfo {
            id: session_id.clone(),
            cwd: managed
                .cwd
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone(),
            state: session_state(&managed),
        })
    }

    pub async fn execute(
        &self,
        session_id: &SessionId,
        request: ExecutionRequest,
    ) -> Result<ExecutionResult, SessionManagerError> {
        self.submit(session_id, request)
            .await?
            .await
            .map_err(|_| SessionManagerError::WorkerStopped)?
    }

    pub async fn submit(
        &self,
        session_id: &SessionId,
        request: ExecutionRequest,
    ) -> Result<oneshot::Receiver<Result<ExecutionResult, SessionManagerError>>, SessionManagerError>
    {
        let managed = self.session(session_id)?;
        let _submit = managed.submit.lock().await;
        if session_state(&managed) != SessionLifecycle::Active {
            return Err(SessionManagerError::SessionClosed(session_id.clone()));
        }
        let request_id = request.request_id.clone();
        managed
            .known_requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(request_id.clone());
        managed
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(request_id.clone(), request.cancellation.clone());
        emit(
            &self.inner.observer,
            SessionEvent::ExecutionAccepted {
                session_id: session_id.clone(),
                request_id: request_id.clone(),
            },
        );
        let (response, receiver) = oneshot::channel();
        managed
            .queue
            .send(ExecutionJob::Execute {
                request: Box::new(request),
                response,
            })
            .await
            .map_err(|_| SessionManagerError::WorkerStopped)?;
        drop(_submit);
        Ok(receiver)
    }

    pub async fn cancel(&self, session_id: &SessionId, request_id: &RequestId) -> CancelState {
        let Ok(managed) = self.session(session_id) else {
            return CancelState::UnknownRequest;
        };
        let active = managed
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(cancellation) = active.get(request_id) else {
            return if managed
                .known_requests
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains(request_id)
            {
                CancelState::AlreadyFinished
            } else {
                CancelState::UnknownRequest
            };
        };
        cancellation.cancel();
        CancelState::Accepted
    }

    pub async fn close(&self, session_id: &SessionId) -> Result<(), SessionManagerError> {
        let managed = self.session(session_id)?;
        let _submit = managed.submit.lock().await;
        if session_state(&managed) == SessionLifecycle::Closed {
            return Err(SessionManagerError::SessionClosed(session_id.clone()));
        }
        set_session_state(&managed, SessionLifecycle::Closing);
        for cancellation in managed
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
        {
            cancellation.cancel();
        }
        let (response, receiver) = oneshot::channel();
        managed
            .queue
            .send(ExecutionJob::Close { response })
            .await
            .map_err(|_| SessionManagerError::WorkerStopped)?;
        drop(_submit);
        receiver
            .await
            .map_err(|_| SessionManagerError::WorkerStopped)??;
        self.inner
            .sessions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id);
        Ok(())
    }

    pub async fn close_all(&self) {
        let ids = self
            .inner
            .sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            let _ = self.close(&id).await;
        }
    }

    fn session(&self, id: &SessionId) -> Result<Arc<ManagedSession>, SessionManagerError> {
        self.inner
            .sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| SessionManagerError::UnknownSession(id.clone()))
    }
}

async fn session_worker(
    session_id: SessionId,
    mut session: Session,
    managed: Arc<ManagedSession>,
    mut queue: mpsc::Receiver<ExecutionJob>,
    engine: Engine,
    concurrency: Arc<Semaphore>,
    observer: Option<Arc<dyn SessionEventObserver>>,
) {
    while let Some(job) = queue.recv().await {
        match job {
            ExecutionJob::Execute { request, response } => {
                let request = *request;
                let request_id = request.request_id.clone();
                let cancellation = request.cancellation.clone();
                if cancellation.is_cancelled()
                    || session_state(&managed) != SessionLifecycle::Active
                {
                    finish_request(&managed, &request_id);
                    emit(
                        &observer,
                        SessionEvent::ExecutionCancelled {
                            session_id: session_id.clone(),
                            request_id,
                        },
                    );
                    let _ = response.send(Ok(cancelled_result(&session_id, &request, &session)));
                    continue;
                }
                let permit = concurrency.acquire().await;
                if permit.is_err() || cancellation.is_cancelled() {
                    finish_request(&managed, &request_id);
                    emit(
                        &observer,
                        SessionEvent::ExecutionCancelled {
                            session_id: session_id.clone(),
                            request_id,
                        },
                    );
                    let _ = response.send(Ok(cancelled_result(&session_id, &request, &session)));
                    continue;
                }
                emit(
                    &observer,
                    SessionEvent::ExecutionStarted {
                        session_id: session_id.clone(),
                        request_id: request_id.clone(),
                    },
                );
                let result = engine.execute(&mut session, &request).await;
                *managed
                    .cwd
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = session.cwd().to_path_buf();
                finish_request(&managed, &request_id);
                if result
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.code == "cancelled")
                {
                    emit(
                        &observer,
                        SessionEvent::ExecutionCancelled {
                            session_id: session_id.clone(),
                            request_id,
                        },
                    );
                } else {
                    emit(
                        &observer,
                        SessionEvent::ExecutionFinished {
                            session_id: session_id.clone(),
                            request_id,
                            ok: result.ok,
                            exit_code: result.exit_code,
                        },
                    );
                }
                drop(permit);
                let _ = response.send(Ok(result));
            }
            ExecutionJob::Close { response } => {
                session.cleanup_artifacts();
                set_session_state(&managed, SessionLifecycle::Closed);
                emit(
                    &observer,
                    SessionEvent::SessionClosed {
                        session_id: session_id.clone(),
                    },
                );
                let _ = response.send(Ok(()));
                return;
            }
        }
    }
}

fn finish_request(managed: &ManagedSession, request_id: &RequestId) {
    managed
        .active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(request_id);
}

fn emit(observer: &Option<Arc<dyn SessionEventObserver>>, event: SessionEvent) {
    if let Some(observer) = observer {
        observer.on_event(event);
    }
}

fn session_state(managed: &ManagedSession) -> SessionLifecycle {
    *managed
        .state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_session_state(managed: &ManagedSession, state: SessionLifecycle) {
    *managed
        .state
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
}

fn cancelled_result(
    session_id: &SessionId,
    request: &ExecutionRequest,
    session: &Session,
) -> ExecutionResult {
    let failure = ExecutionFailure::new("cancelled", "request was cancelled before execution");
    ExecutionResult {
        protocol_version: oshell_protocol::PROTOCOL_VERSION,
        session_id: Some(session_id.clone()),
        request_id: Some(request.request_id.clone()),
        ok: false,
        exit_code: 130,
        cwd: session.cwd().to_path_buf(),
        duration_ms: 0,
        stdout: OutputCapture::empty(),
        stderr: OutputCapture::empty(),
        data: None,
        hint: failure.hint.clone(),
        failure: Some(failure),
    }
}
