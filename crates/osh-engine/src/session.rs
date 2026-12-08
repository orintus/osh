use std::process;
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use diffy::create_patch;
use serde_json::{Value, json};
use thiserror::Error;

use osh_protocol::{Capability, SecurityProfile, SessionId, SessionPolicy};

static ROLLBACK_COUNTER: AtomicU64 = AtomicU64::new(0);
static ARTIFACT_SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);
const MAX_PREVIEW_FILE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    id: SessionId,
    cwd: PathBuf,
    environment: BTreeMap<String, String>,
    policy: SessionPolicy,
    transaction: Option<BTreeMap<PathBuf, FileSnapshot>>,
    max_loop_iterations: usize,
    last_exit_code: u8,
    artifact_dir: PathBuf,
}

impl Session {
    pub fn new(id: impl Into<SessionId>, cwd: impl AsRef<Path>) -> Result<Self, SessionError> {
        let cwd = cwd.as_ref();
        if !cwd.is_dir() {
            return Err(SessionError::InvalidCwd(cwd.to_path_buf()));
        }
        let cwd = cwd
            .canonicalize()
            .map_err(|_| SessionError::InvalidCwd(cwd.to_path_buf()))?;
        let artifact_dir = create_artifact_dir();
        Ok(Self {
            id: id.into(),
            cwd: cwd.to_path_buf(),
            environment: BTreeMap::new(),
            policy: SessionPolicy::local(),
            transaction: None,
            max_loop_iterations: 10_000,
            last_exit_code: 0,
            artifact_dir,
        })
    }

    pub fn with_policy(
        id: impl Into<SessionId>,
        cwd: impl AsRef<Path>,
        policy: SessionPolicy,
    ) -> Result<Self, SessionError> {
        let mut session = Self::new(id, cwd)?;
        if let Some(root) = policy.workspace_root() {
            let root = root
                .canonicalize()
                .map_err(|_| SessionError::InvalidWorkspaceRoot(root.to_path_buf()))?;
            if !root.is_dir() {
                return Err(SessionError::InvalidWorkspaceRoot(root));
            }
            if !session.cwd.starts_with(&root) {
                return Err(SessionError::OutsideWorkspace(session.cwd.clone()));
            }
            session.policy = SessionPolicy::managed(
                root,
                [
                    Capability::ReadWorkspace,
                    Capability::WriteWorkspace,
                    Capability::ExecuteCommand,
                ]
                .into_iter()
                .filter(|capability| policy.allows(*capability)),
            );
        } else {
            session.policy = policy;
        }
        Ok(session)
    }

    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    #[must_use]
    pub fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    #[must_use]
    pub fn policy(&self) -> &SessionPolicy {
        &self.policy
    }

    pub fn set_cwd(&mut self, cwd: impl Into<PathBuf>) -> Result<(), SessionError> {
        let cwd = cwd.into();
        if !cwd.is_dir() {
            return Err(SessionError::InvalidCwd(cwd));
        }
        let cwd = cwd
            .canonicalize()
            .map_err(|_| SessionError::InvalidCwd(cwd))?;
        self.ensure_inside_workspace(&cwd)?;
        self.cwd = cwd;
        Ok(())
    }

    pub fn change_directory(&mut self, path: impl AsRef<Path>) -> Result<(), SessionError> {
        let requested = path.as_ref();
        let candidate = if requested.is_absolute() {
            requested.to_path_buf()
        } else {
            self.cwd.join(requested)
        };
        if !candidate.is_dir() {
            return Err(SessionError::InvalidCwd(candidate));
        }
        let candidate = candidate
            .canonicalize()
            .map_err(|_| SessionError::InvalidCwd(candidate))?;
        self.ensure_inside_workspace(&candidate)?;
        self.cwd = candidate;
        Ok(())
    }

    pub fn set_environment(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.environment.insert(key.into(), value.into());
    }

    pub fn unset_environment(&mut self, key: &str) {
        self.environment.remove(key);
    }

    pub fn begin_transaction(&mut self) -> Result<(), SessionError> {
        if self.transaction.is_some() {
            return Err(SessionError::TransactionAlreadyActive);
        }
        self.transaction = Some(BTreeMap::new());
        Ok(())
    }

    pub fn snapshot_before_write(&mut self, path: &Path) -> Result<(), SessionError> {
        let path = self.check_write_path(path)?;
        let Some(transaction) = &mut self.transaction else {
            return Ok(());
        };
        if transaction.contains_key(&path) {
            return Ok(());
        }
        let snapshot = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => FileSnapshot::ExistingDirectory,
            Ok(metadata) => {
                let bytes = fs::read(&path).map_err(|error| {
                    SessionError::TransactionIo(format!(
                        "failed to snapshot `{}`: {error}",
                        path.display()
                    ))
                })?;
                FileSnapshot::Existing {
                    bytes,
                    #[cfg(unix)]
                    mode: {
                        use std::os::unix::fs::PermissionsExt;
                        metadata.permissions().mode()
                    },
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => FileSnapshot::Missing,
            Err(error) => {
                return Err(SessionError::TransactionIo(format!(
                    "failed to inspect `{}`: {error}",
                    path.display()
                )));
            }
        };
        transaction.insert(path, snapshot);
        Ok(())
    }

    pub fn commit_transaction(&mut self) -> Result<usize, SessionError> {
        let transaction = self
            .transaction
            .take()
            .ok_or(SessionError::TransactionNotActive)?;
        Ok(transaction.len())
    }

    pub fn preview_transaction(&self, max_bytes: usize) -> Result<Value, SessionError> {
        let transaction = self
            .transaction
            .as_ref()
            .ok_or(SessionError::TransactionNotActive)?;
        let budget = max_bytes.max(1);
        let mut used = 0;
        let mut truncated = false;
        let mut entries = Vec::new();
        for (path, snapshot) in transaction {
            let Some(mut entry) = preview_entry(self, path, snapshot)? else {
                continue;
            };
            if let Some(diff) = entry.diff.take() {
                if used >= budget {
                    entry.diff_omitted = Some("output_budget");
                    truncated = true;
                } else {
                    let (diff, diff_truncated) = truncate_utf8(&diff, budget - used);
                    used += diff.len();
                    if diff_truncated {
                        entry.truncated = true;
                        truncated = true;
                    }
                    entry.diff = Some(diff);
                }
            }
            entries.push(json!({
                "path": entry.path,
                "change": entry.change,
                "binary": entry.binary,
                "mode_changed": entry.mode_changed,
                "diff": entry.diff,
                "diff_omitted": entry.diff_omitted,
                "truncated": entry.truncated
            }));
        }
        Ok(json!({
            "transaction": "preview",
            "files": transaction.len(),
            "changed": entries.len(),
            "truncated": truncated,
            "entries": entries
        }))
    }

    pub fn rollback_transaction(&mut self) -> Result<usize, SessionError> {
        let transaction = self
            .transaction
            .as_ref()
            .ok_or(SessionError::TransactionNotActive)?
            .clone();
        let mut paths = transaction.keys().collect::<Vec<_>>();
        paths.sort_by(|left, right| {
            right
                .components()
                .count()
                .cmp(&left.components().count())
                .then_with(|| right.cmp(left))
        });
        for path in paths {
            let snapshot = transaction
                .get(path)
                .ok_or_else(|| SessionError::TransactionIo("snapshot disappeared".to_owned()))?;
            restore_snapshot(path, snapshot)?;
        }
        self.transaction = None;
        Ok(transaction.len())
    }

    #[must_use]
    pub fn transaction_active(&self) -> bool {
        self.transaction.is_some()
    }

    #[must_use]
    pub fn max_loop_iterations(&self) -> usize {
        self.max_loop_iterations
    }

    pub fn set_max_loop_iterations(&mut self, value: usize) {
        self.max_loop_iterations = value.max(1);
    }

    #[must_use]
    pub fn last_exit_code(&self) -> u8 {
        self.last_exit_code
    }

    pub fn set_last_exit_code(&mut self, value: u8) {
        self.last_exit_code = value;
    }

    #[must_use]
    pub fn artifact_dir(&self) -> &Path {
        &self.artifact_dir
    }

    pub fn cleanup_artifacts(&self) {
        let _ = fs::remove_dir_all(&self.artifact_dir);
    }

    pub fn require(&self, capability: Capability) -> Result<(), SessionError> {
        if self.policy.allows(capability) {
            Ok(())
        } else {
            Err(SessionError::CapabilityDenied(capability))
        }
    }

    pub fn check_read_path(&self, path: &Path) -> Result<PathBuf, SessionError> {
        let candidate = self.resolve_candidate(path);
        if self.policy.profile() == SecurityProfile::Local {
            return Ok(candidate);
        }
        let resolved = self
            .resolve_candidate(path)
            .canonicalize()
            .map_err(|_| SessionError::PathOutsideWorkspace(path.to_path_buf()))?;
        self.ensure_inside_workspace(&resolved)?;
        Ok(resolved)
    }

    pub fn check_write_path(&self, path: &Path) -> Result<PathBuf, SessionError> {
        let candidate = self.resolve_candidate(path);
        if self.policy.profile() == SecurityProfile::Local {
            return Ok(candidate);
        }
        let resolved = if candidate.exists() {
            candidate
                .canonicalize()
                .map_err(|_| SessionError::PathOutsideWorkspace(path.to_path_buf()))?
        } else {
            let parent = candidate
                .parent()
                .ok_or_else(|| SessionError::PathOutsideWorkspace(path.to_path_buf()))?;
            let parent = parent
                .canonicalize()
                .map_err(|_| SessionError::PathOutsideWorkspace(path.to_path_buf()))?;
            parent.join(
                candidate
                    .file_name()
                    .ok_or_else(|| SessionError::PathOutsideWorkspace(path.to_path_buf()))?,
            )
        };
        self.ensure_inside_workspace(&resolved)?;
        Ok(resolved)
    }

    fn resolve_candidate(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd.join(path)
        }
    }

    fn ensure_inside_workspace(&self, path: &Path) -> Result<(), SessionError> {
        if self.policy.profile() == SecurityProfile::Managed
            && self
                .policy
                .workspace_root()
                .is_some_and(|root| !path.starts_with(root))
        {
            return Err(SessionError::PathOutsideWorkspace(path.to_path_buf()));
        }
        Ok(())
    }
}

fn create_artifact_dir() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library/Caches/osh/outputs"))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .map(|path| path.join("osh/outputs"))
    }
    .unwrap_or_else(|| std::env::temp_dir().join("osh-outputs"));
    cleanup_expired_artifacts(&base);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let sequence = ARTIFACT_SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let process_id = process::id();
    let directory = base.join(format!("session-{process_id}-{nonce}-{sequence}"));
    if fs::create_dir_all(&directory).is_ok() {
        return directory;
    }
    let fallback = std::env::temp_dir().join(format!(
        "osh-outputs-session-{process_id}-{nonce}-{sequence}"
    ));
    let _ = fs::create_dir_all(&fallback);
    fallback
}

fn cleanup_expired_artifacts(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let expired = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age.as_secs() > 24 * 60 * 60);
        if expired {
            if metadata.is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            } else {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("session cwd is not a directory: {0}")]
    InvalidCwd(PathBuf),
    #[error("managed workspace root is invalid: {0}")]
    InvalidWorkspaceRoot(PathBuf),
    #[error("session cwd is outside the managed workspace: {0}")]
    OutsideWorkspace(PathBuf),
    #[error("path is outside the managed workspace: {0}")]
    PathOutsideWorkspace(PathBuf),
    #[error("capability denied: {0:?}")]
    CapabilityDenied(Capability),
    #[error("a transaction is already active")]
    TransactionAlreadyActive,
    #[error("no transaction is active")]
    TransactionNotActive,
    #[error("transaction operation failed: {0}")]
    TransactionIo(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FileSnapshot {
    ExistingDirectory,
    Existing {
        bytes: Vec<u8>,
        #[cfg(unix)]
        mode: u32,
    },
    Missing,
}

struct PreviewEntry {
    path: String,
    change: &'static str,
    binary: bool,
    mode_changed: bool,
    diff: Option<String>,
    diff_omitted: Option<&'static str>,
    truncated: bool,
}

enum CurrentNode {
    Missing,
    Directory,
    File { bytes: Vec<u8>, mode: u32 },
    Other,
}

fn preview_entry(
    session: &Session,
    path: &Path,
    snapshot: &FileSnapshot,
) -> Result<Option<PreviewEntry>, SessionError> {
    let current = current_node(path)?;
    let root = session
        .policy()
        .workspace_root()
        .unwrap_or_else(|| session.cwd());
    let display_path = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned();
    let mut entry = PreviewEntry {
        path: display_path.clone(),
        change: "",
        binary: false,
        mode_changed: mode_changed(snapshot, &current),
        diff: None,
        diff_omitted: None,
        truncated: false,
    };

    match (snapshot, &current) {
        (FileSnapshot::ExistingDirectory, CurrentNode::Directory)
        | (FileSnapshot::Missing, CurrentNode::Missing) => return Ok(None),
        (FileSnapshot::ExistingDirectory, CurrentNode::Missing) => {
            entry.change = "directory_deleted";
        }
        (FileSnapshot::ExistingDirectory, _) => {
            entry.change = "type_changed";
        }
        (FileSnapshot::Missing, CurrentNode::Directory) => {
            entry.change = "directory_added";
        }
        (FileSnapshot::Missing, CurrentNode::File { bytes, .. }) => {
            entry.change = "added";
            apply_diff(&mut entry, &display_path, &[], bytes);
        }
        (FileSnapshot::Existing { bytes: old, .. }, CurrentNode::Missing) => {
            entry.change = "deleted";
            apply_diff(&mut entry, &display_path, old, &[]);
        }
        (FileSnapshot::Existing { .. }, CurrentNode::Directory) => {
            entry.change = "type_changed";
        }
        (FileSnapshot::Existing { bytes: old, .. }, CurrentNode::File { bytes: new, .. }) => {
            if old == new && !entry.mode_changed {
                return Ok(None);
            }
            entry.change = if old == new {
                "mode_changed"
            } else {
                "modified"
            };
            if old != new {
                apply_diff(&mut entry, &display_path, old, new);
            }
        }
        (_, CurrentNode::Other) => {
            entry.change = "type_changed";
        }
    }
    Ok(Some(entry))
}

fn current_node(path: &Path) -> Result<CurrentNode, SessionError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CurrentNode::Missing);
        }
        Err(error) => {
            return Err(SessionError::TransactionIo(format!(
                "failed to inspect `{}`: {error}",
                path.display()
            )));
        }
    };
    if metadata.is_dir() {
        return Ok(CurrentNode::Directory);
    }
    if !metadata.is_file() {
        return Ok(CurrentNode::Other);
    }
    let bytes = fs::read(path).map_err(|error| {
        SessionError::TransactionIo(format!("failed to read `{}`: {error}", path.display()))
    })?;
    Ok(CurrentNode::File {
        bytes,
        mode: metadata_mode(&metadata),
    })
}

fn apply_diff(entry: &mut PreviewEntry, path: &str, old: &[u8], new: &[u8]) {
    if old.len() > MAX_PREVIEW_FILE_BYTES || new.len() > MAX_PREVIEW_FILE_BYTES {
        entry.diff_omitted = Some("file_too_large");
        return;
    }
    let (Ok(old), Ok(new)) = (std::str::from_utf8(old), std::str::from_utf8(new)) else {
        entry.binary = true;
        entry.diff_omitted = Some("binary");
        return;
    };
    if old.as_bytes().contains(&0) || new.as_bytes().contains(&0) {
        entry.binary = true;
        entry.diff_omitted = Some("binary");
        return;
    }
    let rendered = create_patch(old, new)
        .to_string()
        .replacen("--- original\n", &format!("--- a/{path}\n"), 1)
        .replacen("+++ modified\n", &format!("+++ b/{path}\n"), 1);
    entry.diff = Some(rendered);
}

#[cfg(unix)]
fn metadata_mode(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode()
}

#[cfg(not(unix))]
fn metadata_mode(_: &fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn mode_changed(snapshot: &FileSnapshot, current: &CurrentNode) -> bool {
    matches!(
        (snapshot, current),
        (
            FileSnapshot::Existing { mode, .. },
            CurrentNode::File {
                mode: current_mode,
                ..
            }
        ) if mode != current_mode
    )
}

#[cfg(not(unix))]
fn mode_changed(_: &FileSnapshot, _: &CurrentNode) -> bool {
    false
}

fn truncate_utf8(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let mut end = 0;
    for (index, character) in text.char_indices() {
        let next = index + character.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    (text[..end].to_owned(), true)
}

fn restore_snapshot(path: &Path, snapshot: &FileSnapshot) -> Result<(), SessionError> {
    if matches!(snapshot, FileSnapshot::ExistingDirectory) {
        return Ok(());
    }
    let FileSnapshot::Existing {
        bytes,
        #[cfg(unix)]
        mode,
    } = snapshot
    else {
        if path.exists() {
            let metadata = fs::metadata(path)
                .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
            if metadata.is_dir() {
                fs::remove_dir(path)
                    .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
            } else {
                fs::remove_file(path)
                    .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
            }
        }
        return Ok(());
    };
    let parent = path.parent().ok_or_else(|| {
        SessionError::TransactionIo(format!("`{}` has no parent", path.display()))
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| SessionError::TransactionIo(error.to_string()))?
        .as_nanos();
    let sequence = ROLLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(".osh-rollback-{file_name}-{nonce}-{sequence}.tmp"));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
        file.write_all(bytes)
            .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(*mode))
                .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
        }
        file.sync_all()
            .map_err(|error| SessionError::TransactionIo(error.to_string()))?;
        fs::rename(&temporary, path).map_err(|error| SessionError::TransactionIo(error.to_string()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
