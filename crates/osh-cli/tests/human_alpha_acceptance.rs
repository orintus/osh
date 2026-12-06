use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use serde_json::{Value, json};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const PROCESS_SETTLE_TIMEOUT: Duration = Duration::from_secs(2);

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn scenario_1_search_read_and_open_code() {
    let directory = TempDirectory::new("accept-search");
    fs::create_dir(directory.path().join(".git")).expect("create git marker");
    let source = "\
pub struct Engine;\n\
\n\
pub fn locate_needle() -> &'static str {\n\
    \"needle-value\"\n\
}\n";
    fs::write(directory.path().join("lib.rs"), source).expect("write source fixture");

    let mut server = ServerSession::local(directory.path());

    let search = server.request(
        "search",
        json!({
            "mode": "structured",
            "operation": {
                "op": "code_search",
                "pattern": "needle",
                "path": ".",
                "glob": "*.rs",
                "context_lines": 1
            }
        }),
    );
    assert_result_ok("search", &search);
    let matches = search["result"]["data"]["matches"]
        .as_array()
        .expect("search matches");
    assert!(!matches.is_empty(), "{search:#}");
    assert!(
        matches.iter().all(|item| item["path"] == "lib.rs"),
        "{search:#}"
    );

    let read = server.request(
        "read",
        json!({
            "mode": "structured",
            "operation": {
                "op": "fs_read",
                "path": "lib.rs",
                "start_line": 3,
                "max_lines": 3
            }
        }),
    );
    assert_result_ok("read", &read);
    let text = read["result"]["data"]["text"].as_str().expect("read text");
    assert!(text.contains("locate_needle"), "{read:#}");
    assert!(text.contains("needle-value"), "{read:#}");

    assert!(server.finish().success());
}

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn scenario_2_patch_two_locations_fail_once_and_rollback() {
    let directory = TempDirectory::new("accept-transaction");
    let original = "\
fn alpha() {\n\
    let needle = 1;\n\
}\n\
fn beta() {\n\
    let needle = 2;\n\
}\n";
    fs::write(directory.path().join("main.rs"), original).expect("write transaction fixture");

    let mut server = ServerSession::local(directory.path());

    let begin = server.request(
        "begin",
        json!({"mode": "structured", "operation": {"op": "tx.begin"}}),
    );
    assert_result_ok("transaction begin", &begin);

    let patch = server.request(
        "patch",
        json!({
            "mode": "structured",
            "operation": {
                "op": "fs_patch",
                "path": "main.rs",
                "edits": [
                    {"old_text": "let needle = 1;", "new_text": "let renamed = 1;"},
                    {"old_text": "let needle = 2;", "new_text": "let renamed = 2;"}
                ]
            }
        }),
    );
    assert_result_ok("two-location patch", &patch);

    let changed = fs::read_to_string(directory.path().join("main.rs")).expect("read patched file");
    assert_eq!(changed.matches("renamed").count(), 2, "{changed}");

    let ambiguous = server.request(
        "ambiguous",
        json!({
            "mode": "structured",
            "operation": {
                "op": "fs_patch",
                "path": "main.rs",
                "edits": [{"old_text": "renamed", "new_text": "broken"}]
            }
        }),
    );
    assert_result_failed("ambiguous patch", &ambiguous, "patch_ambiguous");

    let rollback = server.request(
        "rollback",
        json!({"mode": "structured", "operation": {"op": "tx.rollback"}}),
    );
    assert_result_ok("transaction rollback", &rollback);
    assert_eq!(rollback["result"]["data"]["files"], 1, "{rollback:#}");

    let restored =
        fs::read_to_string(directory.path().join("main.rs")).expect("read restored file");
    assert_eq!(restored, original);
    assert!(server.finish().success());
}

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn scenario_3_run_test_like_process_read_truncated_logs() {
    let directory = TempDirectory::new("accept-test-log");
    write_executable(
        &directory.path().join("acceptance-test"),
        "\
#!/bin/sh
i=1
while [ \"$i\" -le 300 ]; do
    printf 'test line %03d\\n' \"$i\"
    i=$((i + 1))
done
printf 'test result: ok\\n'
",
    );

    let mut server = ServerSession::local(directory.path());
    let run = server.request(
        "run-tests",
        json!({
            "mode": "posix",
            "source": "./acceptance-test",
            "output_limit_bytes": 256
        }),
    );
    assert_result_ok("test execution", &run);
    assert_eq!(run["result"]["stdout"]["truncated"], true, "{run:#}");
    let artifact = run["result"]["stdout"]["artifact"]["id"]
        .as_str()
        .expect("stdout artifact");

    let full = server.request(
        "read-full",
        json!({
            "mode": "structured",
            "operation": {
                "op": "output_read",
                "artifact_id": artifact,
                "max_bytes": 65_536
            }
        }),
    );
    assert_result_ok("read full artifact", &full);
    let full_text = full["result"]["data"]["text"]
        .as_str()
        .expect("full artifact text");
    assert!(full_text.contains("test line 001"), "{full:#}");
    assert!(full_text.contains("test result: ok"), "{full:#}");

    let tail = server.request(
        "read-tail",
        json!({
            "mode": "structured",
            "operation": {
                "op": "output_tail",
                "artifact_id": artifact,
                "max_bytes": 512
            }
        }),
    );
    assert_result_ok("read artifact tail", &tail);
    assert!(
        tail["result"]["data"]["text"]
            .as_str()
            .expect("artifact tail")
            .contains("test line 300"),
        "{tail:#}"
    );

    assert!(server.finish().success());
}

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn scenario_4_mix_primitives_external_commands_redirection_and_heredoc() {
    let directory = TempDirectory::new("accept-pipeline");
    fs::write(directory.path().join("input.txt"), "alpha\nbeta\ngamma\n")
        .expect("write pipeline fixture");

    let mut server = ServerSession::local(directory.path());

    let primitive_pipeline = server.request(
        "primitive-pipeline",
        json!({
            "mode": "pipeline",
            "stages": [
                {
                    "type": "primitive",
                    "operation": {"op": "fs_read", "path": "input.txt", "max_lines": 2}
                },
                {"type": "external", "executable": "head", "arguments": ["-n", "1"]},
                {"type": "external", "executable": "tr", "arguments": ["-d", "\n"]}
            ]
        }),
    );
    assert_result_ok("primitive pipeline", &primitive_pipeline);
    assert_eq!(
        primitive_pipeline["result"]["stdout"]["text"], "alpha",
        "{primitive_pipeline:#}"
    );

    let heredoc = server.request(
        "heredoc",
        json!({
            "mode": "posix",
            "source": "cat <<EOF\none\ntwo\nEOF\n| wc -l > counts.txt && cat counts.txt 2>&1"
        }),
    );
    assert_result_ok("heredoc and redirection", &heredoc);
    assert_eq!(
        heredoc["result"]["stdout"]["text"].as_str().map(str::trim),
        Some("2"),
        "{heredoc:#}"
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("counts.txt"))
            .expect("read counts")
            .trim(),
        "2"
    );

    let fallback = server.request(
        "fallback",
        json!({"mode": "posix", "source": "false || printf 'fallback\\n'"}),
    );
    assert_result_ok("short-circuit fallback", &fallback);
    assert_eq!(fallback["result"]["stdout"]["text"], "fallback\n");

    let chained = server.request(
        "chained",
        json!({"mode": "posix", "source": "true && printf 'chained\\n' 2>&1"}),
    );
    assert_result_ok("short-circuit chain", &chained);
    assert_eq!(chained["result"]["stdout"]["text"], "chained\n");

    assert!(server.finish().success());
}

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn scenario_5_repl_cancel_and_one_shot_pty_cleanup() {
    let directory = TempDirectory::new("accept-repl");
    let binary = osh_binary();

    let repl = run_in_pty(
        &binary,
        &[],
        directory.path(),
        &[
            (Duration::from_millis(350), b"sleep 30\r".as_slice()),
            (Duration::from_millis(350), b"\x03".as_slice()),
            (
                Duration::from_millis(500),
                b"printf 'after-cancel\\n'\r".as_slice(),
            ),
            (Duration::from_millis(350), b"exit\r".as_slice()),
        ],
    );
    assert!(repl.0, "{}", repl.1);
    assert!(repl.1.contains("after-cancel"), "{:?}", repl.1);

    let mut pager_input = String::new();
    for index in 0..200 {
        pager_input.push_str(&format!("pager line {index:03}\n"));
    }
    fs::write(directory.path().join("pager.txt"), pager_input).expect("write pager fixture");

    let pager = run_in_pty(
        &binary,
        &["-c", "less pager.txt"],
        directory.path(),
        &[(Duration::from_millis(500), b"q".as_slice())],
    );
    assert!(pager.0, "{}", pager.1);

    let job_control = run_in_pty(
        &binary,
        &[],
        directory.path(),
        &[
            (Duration::from_millis(350), b"sleep 30\r".as_slice()),
            (Duration::from_millis(350), b"\x1a".as_slice()),
            (Duration::from_millis(300), b"jobs\r".as_slice()),
            (Duration::from_millis(300), b"bg\r".as_slice()),
            (Duration::from_millis(300), b"fg\r".as_slice()),
            (Duration::from_millis(300), b"\x03".as_slice()),
            (Duration::from_millis(300), b"true\r".as_slice()),
            (Duration::from_millis(300), b"exit\r".as_slice()),
        ],
    );
    assert!(job_control.0, "{}", job_control.1);
    assert!(job_control.1.contains("[%1] Stopped"), "{}", job_control.1);
    assert!(
        job_control.1.contains("[%1] continued"),
        "{}",
        job_control.1
    );

    for (name, disown) in [("tracked-job", false), ("disowned-job", true)] {
        let pid_file = directory.path().join(format!("{name}.pid"));
        let done_file = directory.path().join(format!("{name}.done"));
        let executable = directory.path().join(name);
        let body = if disown {
            format!(
                "printf '%s\\n' \"$$\" > '{}'\nsleep 1\nprintf done > '{}'\n",
                pid_file.display(),
                done_file.display()
            )
        } else {
            format!(
                "printf '%s\\n' \"$$\" > '{}'\nsleep 30\n",
                pid_file.display()
            )
        };
        write_executable(&executable, &format!("#!/bin/sh\n{body}"));
        let command = format!("./{name} &\r");
        let mut writes = vec![(Duration::from_millis(400), command.as_bytes())];
        if disown {
            writes.push((Duration::from_millis(300), b"disown %1\r".as_slice()));
        }
        writes.push((Duration::from_millis(300), b"exit\r".as_slice()));
        let cleanup =
            run_in_pty_waiting_for_file(&binary, &[], directory.path(), &writes, &pid_file);
        assert!(cleanup.0, "{}", cleanup.1);
        let process_group = fs::read_to_string(&pid_file)
            .expect("read background job pid")
            .trim()
            .parse::<u32>()
            .expect("parse background job pid");
        if disown {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !done_file.exists() {
                assert!(
                    Instant::now() < deadline,
                    "disowned job did not continue after shell exit"
                );
                thread::sleep(Duration::from_millis(25));
            }
        }
        wait_for_no_process_group(process_group);
    }
}

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn scenario_6_failures_are_structured_and_session_recovers() {
    let directory = TempDirectory::new("accept-failure");
    fs::write(directory.path().join("same.txt"), "same same\n").expect("write ambiguous fixture");

    let mut local = ServerSession::local(directory.path());

    let invalid = local.raw_request("not-json");
    assert_eq!(invalid["error"]["code"], "invalid_request", "{invalid:#}");

    let missing = local.request(
        "missing",
        json!({
            "mode": "posix",
            "source": "osh-definitely-missing-command"
        }),
    );
    assert_result_failed("missing command", &missing, "spawn_error");

    let timeout = local.request(
        "timeout",
        json!({
            "mode": "posix",
            "source": "sleep 1",
            "timeout_ms": 30
        }),
    );
    assert_result_failed("timeout", &timeout, "timeout");

    let ambiguous = local.request(
        "ambiguous",
        json!({
            "mode": "structured",
            "operation": {
                "op": "fs_patch",
                "path": "same.txt",
                "edits": [{"old_text": "same", "new_text": "changed"}]
            }
        }),
    );
    assert_result_failed("ambiguous patch", &ambiguous, "patch_ambiguous");

    let recovered = local.request(
        "recovered",
        json!({"mode": "posix", "source": "printf 'session-recovered\\n'"}),
    );
    assert_result_ok("session recovery", &recovered);
    assert_eq!(recovered["result"]["stdout"]["text"], "session-recovered\n");
    assert!(local.finish().success());

    let outside = directory
        .path()
        .parent()
        .expect("temporary parent")
        .join(format!("outside-{}.txt", unique_nonce()));
    fs::write(&outside, "outside\n").expect("write outside fixture");

    let root = directory.path().canonicalize().expect("canonical root");
    let mut managed = ServerSession::spawn(
        &osh_binary(),
        &root,
        vec![
            "--managed".into(),
            "--workspace-root".into(),
            root.clone().into_os_string(),
            "--allow-read".into(),
            "serve".into(),
            "--stdio".into(),
        ],
    );

    let escaped = managed.request(
        "escape",
        json!({
            "mode": "structured",
            "operation": {
                "op": "fs_read",
                "path": format!("../{}", outside.file_name().expect("outside name").to_string_lossy())
            }
        }),
    );
    assert_result_failed("path escape", &escaped, "path_outside_workspace");

    let denied = managed.request(
        "denied",
        json!({"mode": "posix", "source": "printf denied"}),
    );
    assert_result_failed("capability denial", &denied, "policy_denied");

    let allowed = managed.request(
        "allowed",
        json!({
            "mode": "structured",
            "operation": {"op": "fs_read", "path": "same.txt"}
        }),
    );
    assert_result_ok("managed session recovery", &allowed);

    let _ = fs::remove_file(outside);
    assert!(managed.finish().success());
}

#[test]
#[ignore = "run through scripts/acceptance.sh"]
fn stress_100_mixed_commands_leave_no_resource_growth() {
    let directory = TempDirectory::new("accept-resource");
    fs::create_dir(directory.path().join(".git")).expect("create git marker");
    fs::write(
        directory.path().join("data.txt"),
        "needle alpha\nneedle beta\n",
    )
    .expect("write resource fixture");

    let mut server = ServerSession::local(directory.path());
    for index in 0..10 {
        let response = server.request(&format!("warmup-{index}"), mixed_request(index));
        assert_response_result(&format!("warmup-{index}"), &response);
    }

    let pid = server.pid();
    let baseline_fds = open_fd_count(pid);
    let baseline_rss = resident_set_kib(pid);

    for index in 0..100 {
        let id = format!("stress-{index:03}");
        let response = server.request(&id, mixed_request(index));
        assert_response_result(&id, &response);
        assert_mixed_expectation(index, &response);
    }

    wait_for_no_children(pid);
    let final_fds = open_fd_count(pid);
    let final_rss = resident_set_kib(pid);

    assert!(
        final_fds <= baseline_fds + 4,
        "open fd count grew from {baseline_fds} to {final_fds}"
    );
    assert!(
        final_rss <= baseline_rss + 8 * 1024,
        "RSS grew from {baseline_rss} KiB to {final_rss} KiB"
    );
    eprintln!(
        "resource check: fds {baseline_fds}->{final_fds}, RSS {baseline_rss}->{final_rss} KiB"
    );

    assert!(server.finish().success());
}

fn mixed_request(index: usize) -> Value {
    match index % 10 {
        0 => json!({
            "mode": "posix",
            "source": format!("printf 'cycle-{index:03}\\n' | wc -c")
        }),
        1 => json!({
            "mode": "structured",
            "operation": {
                "op": "fs_read",
                "path": "data.txt",
                "start_line": 1,
                "max_lines": 1
            }
        }),
        2 => json!({"mode": "posix", "source": "pwd"}),
        3 => json!({
            "mode": "structured",
            "operation": {
                "op": "code_search",
                "pattern": "needle",
                "path": ".",
                "glob": "*.txt",
                "context_lines": 0
            }
        }),
        4 => json!({
            "mode": "posix",
            "source": format!("export CYCLE={index}")
        }),
        5 => json!({
            "mode": "posix",
            "source": format!("printf 'line-{index}\\n' | cat")
        }),
        6 => json!({
            "mode": "pipeline",
            "stages": [
                {
                    "type": "primitive",
                    "operation": {"op": "fs_read", "path": "data.txt", "max_lines": 2}
                },
                {"type": "external", "executable": "head", "arguments": ["-n", "1"]}
            ]
        }),
        7 => json!({
            "mode": "posix",
            "source": "false || printf 'recovered\\n'"
        }),
        8 => json!({
            "mode": "posix",
            "source": "printf 'a\\nb\\n' | wc -l"
        }),
        _ => json!({"mode": "posix", "source": "true && printf 'ok\\n'"}),
    }
}

fn assert_mixed_expectation(index: usize, response: &Value) {
    match index % 10 {
        0 => assert!(
            response["result"]["stdout"]["text"]
                .as_str()
                .expect("wc output")
                .trim()
                .parse::<usize>()
                .is_ok()
        ),
        1 => assert!(
            response["result"]["data"]["text"]
                .as_str()
                .expect("read data")
                .contains("needle")
        ),
        3 => assert!(
            !response["result"]["data"]["matches"]
                .as_array()
                .expect("matches")
                .is_empty()
        ),
        7 => assert_eq!(response["result"]["stdout"]["text"], "recovered\n"),
        8 => assert_eq!(
            response["result"]["stdout"]["text"].as_str().map(str::trim),
            Some("2")
        ),
        9 => assert_eq!(response["result"]["stdout"]["text"], "ok\n"),
        _ => {}
    }
}

struct ServerSession {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    responses: Receiver<Option<String>>,
    reader: Option<JoinHandle<()>>,
    session_id: Option<osh_protocol::SessionId>,
}

impl ServerSession {
    fn local(cwd: &Path) -> Self {
        Self::spawn(&osh_binary(), cwd, vec!["serve".into(), "--stdio".into()])
    }

    fn spawn(binary: &Path, cwd: &Path, arguments: Vec<OsString>) -> Self {
        let mut command = Command::new(binary);
        command
            .current_dir(cwd)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn().expect("start osh stdio server");
        let stdin = child.stdin.take().expect("server stdin");
        let stdout = child.stdout.take().expect("server stdout");
        let (sender, responses) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) => {
                        if sender.send(Some(line)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = sender
                            .send(Some(json!({"reader_error": error.to_string()}).to_string()));
                        break;
                    }
                }
            }
            let _ = sender.send(None);
        });
        let mut session = Self {
            child: Some(child),
            stdin: Some(stdin),
            responses,
            reader: Some(reader),
            session_id: None,
        };
        let create = json!({
            "protocol_version": 2,
            "type": "request",
            "id": "session-create",
            "method": "session.create",
            "params": {}
        });
        session.send_line(&create.to_string());
        let response = session.receive_matching(Some("session-create"));
        let session_id = response["result"]["session_id"]
            .as_str()
            .expect("created session id");
        session.session_id = Some(osh_protocol::SessionId::new(session_id));
        session
    }

    fn pid(&self) -> u32 {
        self.child.as_ref().expect("live server").id()
    }

    fn request(&mut self, id: &str, request: Value) -> Value {
        let envelope = json!({
            "protocol_version": 2,
            "type": "request",
            "id": id,
            "method": "execute",
            "params": {
                "session_id": self.session_id.as_ref().expect("session id"),
                "request": request
            }
        });
        self.send_line(&envelope.to_string());
        let response = self.receive_matching(Some(id));
        assert_eq!(response["id"], id, "{response:#}");
        response
    }

    fn raw_request(&mut self, source: &str) -> Value {
        self.send_line(source);
        self.receive_matching(None)
    }

    fn send_line(&mut self, line: &str) {
        let stdin = self.stdin.as_mut().expect("server stdin");
        stdin
            .write_all(line.as_bytes())
            .expect("write server request");
        stdin.write_all(b"\n").expect("write request newline");
        stdin.flush().expect("flush server request");
    }

    fn receive_matching(&self, expected_id: Option<&str>) -> Value {
        loop {
            let line = self
                .responses
                .recv_timeout(REQUEST_TIMEOUT)
                .expect("server response before timeout")
                .expect("server stdout remained open");
            let response: Value = serde_json::from_str(&line).expect("parse server response");
            if response["type"] == "event" {
                continue;
            }
            if let Some(expected_id) = expected_id
                && response["id"] != expected_id
            {
                continue;
            }
            return response;
        }
    }

    fn finish(mut self) -> ExitStatus {
        self.stdin.take();
        let mut child = self.child.take().expect("live server");
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = child.try_wait().expect("poll server process") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("server did not exit after stdin closed");
            }
            thread::sleep(Duration::from_millis(25));
        };
        if let Some(reader) = self.reader.take() {
            reader.join().expect("join server reader");
        }
        status
    }
}

impl Drop for ServerSession {
    fn drop(&mut self) {
        self.stdin.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn run_in_pty(
    binary: &Path,
    arguments: &[&str],
    cwd: &Path,
    writes: &[(Duration, &[u8])],
) -> (bool, String) {
    run_in_pty_inner(binary, arguments, cwd, writes, None)
}

fn run_in_pty_waiting_for_file(
    binary: &Path,
    arguments: &[&str],
    cwd: &Path,
    writes: &[(Duration, &[u8])],
    readiness_file: &Path,
) -> (bool, String) {
    run_in_pty_inner(binary, arguments, cwd, writes, Some(readiness_file))
}

fn run_in_pty_inner(
    binary: &Path,
    arguments: &[&str],
    cwd: &Path,
    writes: &[(Duration, &[u8])],
    readiness_file: Option<&Path>,
) -> (bool, String) {
    let state_directory = TempDirectory::new("pty-state");
    let system = native_pty_system();
    let pair = system
        .openpty(PtySize {
            rows: 30,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("open acceptance PTY");
    let mut command = CommandBuilder::new(binary);
    command.args(arguments);
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    command.env("XDG_STATE_HOME", state_directory.path());
    let mut child = pair
        .slave
        .spawn_command(command)
        .expect("spawn osh in acceptance PTY");
    drop(pair.slave);
    let process_group = child.process_id().expect("PTY process id");
    let mut reader = pair.master.try_clone_reader().expect("PTY reader");
    let mut writer = pair.master.take_writer().expect("PTY writer");
    let output_thread = thread::spawn(move || {
        let mut output = Vec::new();
        let _ = reader.read_to_end(&mut output);
        output
    });

    for (delay, bytes) in writes {
        thread::sleep(*delay);
        writer.write_all(bytes).expect("write PTY input");
        writer.flush().expect("flush PTY input");
        if let Some(readiness_file) = readiness_file {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !readiness_file.exists() {
                assert!(
                    Instant::now() < deadline,
                    "PTY readiness file was not created: {}",
                    readiness_file.display()
                );
                thread::sleep(Duration::from_millis(25));
            }
        }
    }

    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll PTY child") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(25));
    };
    drop(writer);
    drop(pair.master);
    let output = output_thread.join().expect("join PTY output");
    let output = String::from_utf8_lossy(&output).into_owned();
    let Some(status) = status else {
        panic!("PTY child did not exit; output:\n{output}");
    };
    wait_for_no_process_group(process_group);
    (status.success(), output)
}

fn assert_response_result(label: &str, response: &Value) {
    assert!(
        response.get("result").is_some(),
        "{label} did not return a result: {response:#}"
    );
}

fn assert_result_ok(label: &str, response: &Value) {
    assert_eq!(
        response["result"]["ok"], true,
        "{label} failed: {response:#}"
    );
}

fn assert_result_failed(label: &str, response: &Value, code: &str) {
    assert_eq!(
        response["result"]["failure"]["code"], code,
        "{label} returned the wrong failure: {response:#}"
    );
    assert!(
        response["result"]["failure"]["hint"]
            .as_str()
            .is_some_and(|hint| !hint.is_empty()),
        "{label} did not return an actionable hint: {response:#}"
    );
}

fn write_executable(path: &Path, source: &str) {
    fs::write(path, source).expect("write executable fixture");
    let mut permissions = fs::metadata(path).expect("fixture metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("make fixture executable");
}

fn open_fd_count(pid: u32) -> usize {
    let proc_fd = PathBuf::from(format!("/proc/{pid}/fd"));
    if proc_fd.is_dir() {
        return fs::read_dir(proc_fd)
            .expect("read process fd directory")
            .count();
    }

    let output = Command::new("lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            "-d",
            "0-999",
            "-F",
            "f",
        ])
        .output()
        .expect("run lsof");
    assert!(
        output.status.success(),
        "lsof failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.starts_with('f'))
        .count()
}

fn resident_set_kib(pid: u32) -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .expect("read process RSS");
    assert!(
        output.status.success(),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("parse process RSS")
}

fn wait_for_no_children(parent: u32) {
    let deadline = Instant::now() + PROCESS_SETTLE_TIMEOUT;
    loop {
        let children = descendant_pids(parent);
        if children.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "process {parent} still has descendants: {children:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

fn descendant_pids(parent: u32) -> Vec<u32> {
    let output = Command::new("ps")
        .args(["-axo", "pid=,ppid="])
        .output()
        .expect("read process table");
    assert!(
        output.status.success(),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let processes = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse::<u32>().ok()?;
            let ppid = fields.next()?.parse::<u32>().ok()?;
            Some((pid, ppid))
        })
        .collect::<Vec<_>>();

    let mut descendants = Vec::new();
    let mut frontier = vec![parent];
    while let Some(current) = frontier.pop() {
        for &(pid, ppid) in &processes {
            if ppid == current {
                descendants.push(pid);
                frontier.push(pid);
            }
        }
    }
    descendants
}

fn wait_for_no_process_group(process_group: u32) {
    let deadline = Instant::now() + PROCESS_SETTLE_TIMEOUT;
    loop {
        let output = Command::new("ps")
            .args(["-axo", "pid=,pgid="])
            .output()
            .expect("read process groups");
        assert!(
            output.status.success(),
            "ps failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let members = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let pid = fields.next()?.parse::<u32>().ok()?;
                let pgid = fields.next()?.parse::<u32>().ok()?;
                Some((pid, pgid))
            })
            .filter_map(|(pid, pgid)| (pgid == process_group).then_some(pid))
            .collect::<Vec<_>>();
        if members.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "process group {process_group} still has members: {members:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

fn osh_binary() -> PathBuf {
    std::env::var_os("OSH_ACCEPTANCE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_osh")))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_nonce() -> u128 {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let sequence = u128::from(TEMP_COUNTER.fetch_add(1, Ordering::Relaxed));
    timestamp + sequence
}

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "osh-{prefix}-{}-{}",
            std::process::id(),
            unique_nonce()
        ));
        fs::create_dir_all(&path).expect("create acceptance fixture directory");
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
