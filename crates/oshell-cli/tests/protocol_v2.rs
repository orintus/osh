use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

#[test]
fn v1_is_rejected_without_terminating_v2_server() {
    let directory = TempDirectory::new("protocol-v1-reject");
    let mut client = WireClient::start(directory.path(), 2);

    client.send_raw(r#"{"id":"old","request":{"mode":"posix","source":"printf old"}}"#);
    let rejected = client.next_non_event();
    assert_eq!(rejected["type"], "error");
    assert_eq!(rejected["error"]["code"], "unsupported_protocol_version");

    let session = client.create_session(directory.path());
    let response = client.execute(
        &session,
        "new",
        json!({"mode": "posix", "source": "printf new"}),
    );
    assert_eq!(response["result"]["stdout"]["text"], "new");
    assert_eq!(client.finish(), 0);
}

#[test]
fn sessions_run_in_parallel_while_same_session_is_fifo() {
    let directory = TempDirectory::new("protocol-concurrency");
    write_executable(
        &directory.path().join("peer-wait"),
        "\
#!/bin/sh
touch \"$1\"
i=0
while [ ! -f \"$2\" ]; do
    i=$((i + 1))
    [ \"$i\" -gt 300 ] && exit 1
    sleep 0.01
done
",
    );
    write_executable(
        &directory.path().join("record"),
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> order.txt\n",
    );

    let mut client = WireClient::start(directory.path(), 2);
    let first = client.create_session(directory.path());
    let second = client.create_session(directory.path());

    client.send_execute(
        &first,
        "peer-a",
        json!({"mode": "posix", "source": "./peer-wait a.ready b.ready"}),
    );
    client.send_execute(
        &second,
        "peer-b",
        json!({"mode": "posix", "source": "./peer-wait b.ready a.ready"}),
    );
    assert_eq!(client.wait_response("peer-a")["result"]["ok"], true);
    assert_eq!(client.wait_response("peer-b")["result"]["ok"], true);

    client.send_execute(
        &first,
        "first",
        json!({"mode": "posix", "source": "./record first"}),
    );
    client.send_execute(
        &first,
        "second",
        json!({"mode": "posix", "source": "./record second"}),
    );
    assert_eq!(client.wait_response("first")["result"]["ok"], true);
    assert_eq!(client.wait_response("second")["result"]["ok"], true);
    assert_eq!(
        fs::read_to_string(directory.path().join("order.txt")).expect("ordered writes"),
        "first\nsecond\n"
    );

    let events = client.events();
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0]["seq"].as_u64() < pair[1]["seq"].as_u64()),
        "{events:#?}"
    );
    for request_id in ["peer-a", "peer-b", "first", "second"] {
        assert_eq!(
            events
                .iter()
                .filter(|event| {
                    event["request_id"] == request_id
                        && matches!(
                            event["event"].as_str(),
                            Some("execution.finished" | "execution.cancelled")
                        )
                })
                .count(),
            1,
            "{request_id}: {events:#?}"
        );
    }
    assert_eq!(client.finish(), 0);
}

#[test]
fn running_queued_and_session_close_cancellation_are_deterministic() {
    let directory = TempDirectory::new("protocol-cancel");
    let mut client = WireClient::start(directory.path(), 2);
    let session = client.create_session(directory.path());

    client.send_execute(
        &session,
        "running",
        json!({"mode": "posix", "source": "sleep 10"}),
    );
    client.wait_for_event(&session, "running", "execution.started");
    client.send_cancel(&session, "cancel-running", "running");
    let cancel = client.wait_response("cancel-running");
    assert_eq!(cancel["result"]["state"], "accepted");
    let running = client.wait_response("running");
    assert_eq!(running["result"]["exit_code"], 130);
    assert_eq!(running["result"]["failure"]["code"], "cancelled");

    client.send_execute(
        &session,
        "active",
        json!({"mode": "posix", "source": "sleep 10"}),
    );
    client.wait_for_event(&session, "active", "execution.started");
    client.send_execute(
        &session,
        "queued",
        json!({"mode": "posix", "source": "sleep 10"}),
    );
    client.send_cancel(&session, "cancel-queued", "queued");
    assert_eq!(
        client.wait_response("cancel-queued")["result"]["state"],
        "accepted"
    );
    client.send_cancel(&session, "cancel-active", "active");
    assert_eq!(
        client.wait_response("cancel-active")["result"]["state"],
        "accepted"
    );
    assert_eq!(
        client.wait_response("queued")["result"]["failure"]["code"],
        "cancelled"
    );
    assert_eq!(
        client.wait_response("active")["result"]["failure"]["code"],
        "cancelled"
    );

    client.send_execute(
        &session,
        "before-close",
        json!({"mode": "posix", "source": "sleep 10"}),
    );
    client.wait_for_event(&session, "before-close", "execution.started");
    client.send_session_close(&session, "close");
    assert_eq!(client.wait_response("close")["result"]["closed"], true);
    assert_eq!(
        client.wait_response("before-close")["result"]["failure"]["code"],
        "cancelled"
    );
    client.wait_for_event(&session, "before-close", "execution.cancelled");
    assert_eq!(client.finish(), 0);
}

#[test]
fn process_control_is_scoped_to_the_owning_session() {
    let directory = TempDirectory::new("protocol-process");
    write_executable(
        &directory.path().join("hold"),
        "\
#!/bin/sh
touch \"$1\"
while :; do
    sleep 1
done
",
    );
    let mut client = WireClient::start(directory.path(), 2);
    let owner = client.create_session(directory.path());
    let other = client.create_session(directory.path());
    client.send_execute(
        &owner,
        "hold",
        json!({"mode": "posix", "source": "./hold hold.ready"}),
    );
    wait_for_file(&directory.path().join("hold.ready"));

    let list = client.execute(
        &owner,
        "list-owner",
        json!({
            "mode": "structured",
            "operation": {"op": "process_list"}
        }),
    );
    let handle = list["result"]["data"]["processes"][0]["handle"]
        .as_str()
        .expect("process handle")
        .to_owned();
    let inspect = client.execute(
        &owner,
        "inspect-owner",
        json!({
            "mode": "structured",
            "operation": {"op": "process_inspect", "handle": handle}
        }),
    );
    assert_eq!(inspect["result"]["ok"], true);

    let other_list = client.execute(
        &other,
        "list-other",
        json!({
            "mode": "structured",
            "operation": {"op": "process_list"}
        }),
    );
    assert_eq!(
        other_list["result"]["data"]["processes"]
            .as_array()
            .expect("process list")
            .len(),
        0
    );
    let other_inspect = client.execute(
        &other,
        "inspect-other",
        json!({
            "mode": "structured",
            "operation": {"op": "process_inspect", "handle": handle}
        }),
    );
    assert_eq!(
        other_inspect["result"]["failure"]["code"],
        "process_not_found"
    );

    let kill = client.execute(
        &owner,
        "kill-owner",
        json!({
            "mode": "structured",
            "operation": {"op": "process_kill", "handle": handle}
        }),
    );
    assert_eq!(kill["result"]["ok"], true);
    assert_eq!(client.wait_response("hold")["result"]["exit_code"], 143);
    assert_eq!(client.finish(), 0);
}

struct WireClient {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    reader: BufReader<std::process::ChildStdout>,
    events: Vec<Value>,
    responses: BTreeMap<String, Value>,
    next_request: u64,
}

impl WireClient {
    fn start(cwd: &Path, max_concurrent: usize) -> Self {
        let max_concurrent = max_concurrent.to_string();
        let mut command = Command::new(oshell_binary());
        command
            .current_dir(cwd)
            .args([
                "serve",
                "--stdio",
                "--max-concurrent-requests",
                &max_concurrent,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn().expect("start v2 server");
        let stdin = child.stdin.take().expect("server stdin");
        let stdout = child.stdout.take().expect("server stdout");
        Self {
            child: Some(child),
            stdin: Some(stdin),
            reader: BufReader::new(stdout),
            events: Vec::new(),
            responses: BTreeMap::new(),
            next_request: 1,
        }
    }

    fn create_session(&mut self, cwd: &Path) -> String {
        let id = format!("session-create-{}", self.next_request);
        self.next_request += 1;
        self.send(json!({
            "protocol_version": 2,
            "type": "request",
            "id": id,
            "method": "session.create",
            "params": {"cwd": cwd}
        }));
        self.wait_response(&id)["result"]["session_id"]
            .as_str()
            .expect("session id")
            .to_owned()
    }

    fn execute(&mut self, session: &str, id: &str, request: Value) -> Value {
        self.send_execute(session, id, request);
        self.wait_response(id)
    }

    fn send_execute(&mut self, session: &str, id: &str, request: Value) {
        self.send(json!({
            "protocol_version": 2,
            "type": "request",
            "id": id,
            "method": "execute",
            "params": {
                "session_id": session,
                "request": request
            }
        }));
    }

    fn send_cancel(&mut self, session: &str, id: &str, request_id: &str) {
        self.send(json!({
            "protocol_version": 2,
            "type": "cancel",
            "id": id,
            "session_id": session,
            "request_id": request_id
        }));
    }

    fn send_session_close(&mut self, session: &str, id: &str) {
        self.send(json!({
            "protocol_version": 2,
            "type": "request",
            "id": id,
            "method": "session.close",
            "params": {"session_id": session}
        }));
    }

    fn send_raw(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("server stdin");
        stdin.write_all(line.as_bytes()).expect("write frame");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush frame");
    }

    fn send(&mut self, value: Value) {
        self.send_raw(&value.to_string());
    }

    fn wait_response(&mut self, id: &str) -> Value {
        if let Some(response) = self.responses.remove(id) {
            return response;
        }
        loop {
            let frame = self.read_frame();
            if frame["type"] == "event" {
                self.events.push(frame);
                continue;
            }
            let response_id = frame["id"].as_str().unwrap_or_default();
            if response_id == id {
                return frame;
            }
            if !response_id.is_empty() {
                self.responses.insert(response_id.to_owned(), frame);
            }
        }
    }

    fn next_non_event(&mut self) -> Value {
        loop {
            let frame = self.read_frame();
            if frame["type"] == "event" {
                self.events.push(frame);
                continue;
            }
            return frame;
        }
    }

    fn wait_for_event(&mut self, session: &str, request_id: &str, kind: &str) {
        if self.events.iter().any(|event| {
            event["session_id"] == session
                && event["request_id"] == request_id
                && event["event"] == kind
        }) {
            return;
        }
        loop {
            let frame = self.read_frame();
            if frame["type"] == "event" {
                let matched = frame["session_id"] == session
                    && frame["request_id"] == request_id
                    && frame["event"] == kind;
                self.events.push(frame);
                if matched {
                    return;
                }
                continue;
            }
            let response_id = frame["id"].as_str().unwrap_or_default();
            if !response_id.is_empty() {
                self.responses.insert(response_id.to_owned(), frame);
            }
        }
    }

    fn events(&self) -> Vec<Value> {
        self.events.clone()
    }

    fn read_frame(&mut self) -> Value {
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("read frame");
        assert!(!line.is_empty(), "server closed stdout unexpectedly");
        serde_json::from_str(&line).expect("parse frame")
    }

    fn finish(mut self) -> i32 {
        self.stdin.take();
        self.child
            .take()
            .expect("server child")
            .wait()
            .expect("wait for server")
            .code()
            .unwrap_or(1)
    }
}

impl Drop for WireClient {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn write_executable(path: &Path, source: &str) {
    fs::write(path, source).expect("write executable");
    let mut permissions = fs::metadata(path).expect("script metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("make executable");
}

fn wait_for_file(path: &Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !path.exists() {
        assert!(std::time::Instant::now() < deadline, "{}", path.display());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn oshell_binary() -> PathBuf {
    std::env::var_os("OSHELL_ACCEPTANCE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_oshell")))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new(prefix: &str) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "oshell-{prefix}-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
