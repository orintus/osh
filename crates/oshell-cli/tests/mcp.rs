use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rmcp::{
    Peer, RoleClient, ServiceExt,
    model::{CallToolRequestParams, CallToolResult, JsonObject},
};
use serde_json::{Value, json};
use tokio::process::{Child, Command};

#[tokio::test(flavor = "current_thread")]
async fn mcp_exposes_and_executes_structured_tools() {
    let directory = TempDirectory::new("mcp-tools");
    fs::write(directory.path().join("sample.txt"), "before\n").expect("sample file");
    fs::create_dir(directory.path().join("sub")).expect("subdirectory");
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

    let (client, mut child) = start_mcp(directory.path(), &[]).await;
    let tools = client.list_tools(None).await.expect("list tools");
    let names = tools
        .tools
        .iter()
        .map(|tool| tool.name.to_string())
        .collect::<BTreeSet<_>>();
    for expected in [
        "oshell_fs_read",
        "oshell_code_search",
        "oshell_fs_patch",
        "oshell_output_read",
        "oshell_output_tail",
        "oshell_execute",
        "oshell_session_info",
        "oshell_pwd",
        "oshell_cd",
        "oshell_export",
        "oshell_unset",
        "oshell_tx_begin",
        "oshell_tx_commit",
        "oshell_tx_rollback",
        "oshell_cancel",
        "oshell_process_list",
        "oshell_process_inspect",
        "oshell_process_kill",
    ] {
        assert!(names.contains(expected), "missing {expected}: {names:#?}");
    }

    let peer = client.peer().clone();
    assert_tool_ok(call_tool(&peer, "oshell_fs_read", json!({"path": "sample.txt"})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_code_search",
            json!({"pattern": "before", "path": ".", "glob": "*.txt"}),
        )
        .await,
    );
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_fs_patch",
            json!({
                "path": "sample.txt",
                "edits": [{"old_text": "before", "new_text": "after"}]
            }),
        )
        .await,
    );
    assert_tool_ok(call_tool(&peer, "oshell_execute", json!({"source": "printf hello"})).await);
    assert_tool_ok(call_tool(&peer, "oshell_session_info", json!({})).await);
    assert_tool_ok(call_tool(&peer, "oshell_pwd", json!({})).await);
    assert_tool_ok(call_tool(&peer, "oshell_cd", json!({"path": "sub"})).await);
    assert_tool_ok(call_tool(&peer, "oshell_cd", json!({"path": ".."})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_export",
            json!({"key": "MODE", "value": "test"}),
        )
        .await,
    );
    assert_tool_ok(call_tool(&peer, "oshell_unset", json!({"key": "MODE"})).await);

    assert_tool_ok(call_tool(&peer, "oshell_tx_begin", json!({})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_fs_patch",
            json!({
                "path": "sample.txt",
                "edits": [{"old_text": "after", "new_text": "rolled"}]
            }),
        )
        .await,
    );
    assert_tool_ok(call_tool(&peer, "oshell_tx_rollback", json!({})).await);
    assert_eq!(
        fs::read_to_string(directory.path().join("sample.txt")).expect("rolled file"),
        "after\n"
    );
    assert_tool_ok(call_tool(&peer, "oshell_tx_begin", json!({})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_fs_patch",
            json!({
                "path": "sample.txt",
                "edits": [{"old_text": "after", "new_text": "committed"}]
            }),
        )
        .await,
    );
    assert_tool_ok(call_tool(&peer, "oshell_tx_commit", json!({})).await);

    let long = call_tool(
        &peer,
        "oshell_execute",
        json!({"source": "seq 1 200", "output_limit_bytes": 64}),
    )
    .await;
    let artifact =
        long.structured_content.as_ref().expect("structured result")["stdout"]["artifact"]["id"]
            .as_str()
            .expect("artifact id")
            .to_owned();
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_output_read",
            json!({"artifact_id": artifact, "max_bytes": 4096}),
        )
        .await,
    );
    assert_tool_ok(
        call_tool(
            &peer,
            "oshell_output_tail",
            json!({"artifact_id": artifact, "max_bytes": 256}),
        )
        .await,
    );

    assert_tool_ok(call_tool(&peer, "oshell_process_list", json!({})).await);

    let hold_peer = peer.clone();
    let hold = tokio::spawn(async move {
        call_tool(
            &hold_peer,
            "oshell_execute",
            json!({
                "source": "./hold hold.ready",
                "request_id": "hold-request"
            }),
        )
        .await
    });
    wait_for_file(&directory.path().join("hold.ready")).await;
    let processes = call_tool(&peer, "oshell_process_list", json!({})).await;
    assert_ne!(processes.is_error, Some(true), "{processes:#?}");
    let handle =
        processes.structured_content.as_ref().expect("process list")["processes"][0]["handle"]
            .as_str()
            .expect("process handle")
            .to_owned();
    assert_tool_ok(call_tool(&peer, "oshell_process_inspect", json!({"handle": handle})).await);
    assert_tool_ok(call_tool(&peer, "oshell_process_kill", json!({"handle": handle})).await);
    let held = hold.await.expect("hold task");
    assert_eq!(held.is_error, Some(true), "{held:#?}");
    assert_eq!(
        held.structured_content.as_ref().expect("hold result")["exit_code"],
        143
    );

    let cancel_peer = peer.clone();
    let cancellable = tokio::spawn(async move {
        call_tool(
            &cancel_peer,
            "oshell_execute",
            json!({
                "source": "./hold cancel.ready",
                "request_id": "cancel-request"
            }),
        )
        .await
    });
    wait_for_file(&directory.path().join("cancel.ready")).await;
    let cancelled = call_tool(
        &peer,
        "oshell_cancel",
        json!({"request_id": "cancel-request"}),
    )
    .await;
    assert_ne!(cancelled.is_error, Some(true), "{cancelled:#?}");
    assert_eq!(
        cancelled.structured_content.as_ref().expect("cancel")["state"],
        "accepted"
    );
    let cancelled = cancellable.await.expect("cancel task");
    assert_eq!(
        cancelled
            .structured_content
            .as_ref()
            .expect("cancel result")["failure"]["code"],
        "cancelled"
    );

    client.cancel().await.expect("cancel MCP client");
    let status = child.wait().await.expect("wait for MCP server");
    assert!(status.success());
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_managed_mode_rejects_path_escape() {
    let directory = TempDirectory::new("mcp-managed");
    let outside = directory
        .path()
        .parent()
        .expect("parent")
        .join(format!("mcp-outside-{}.txt", std::process::id()));
    fs::write(&outside, "secret").expect("outside file");

    let root = directory.path().to_string_lossy().into_owned();
    let (client, mut child) = start_mcp(
        directory.path(),
        &["--managed", "--workspace-root", &root, "--allow-read"],
    )
    .await;
    let peer = client.peer().clone();
    let result = call_tool(
        &peer,
        "oshell_fs_read",
        json!({"path": format!("../{}", outside.file_name().expect("name").to_string_lossy())}),
    )
    .await;
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content.as_ref().expect("error result")["failure"]["code"],
        "path_outside_workspace"
    );
    let _ = fs::remove_file(outside);
    client.cancel().await.expect("cancel MCP client");
    let status = child.wait().await.expect("wait for MCP server");
    assert!(status.success());
}

async fn start_mcp(
    cwd: &Path,
    extra_arguments: &[&str],
) -> (rmcp::service::RunningService<RoleClient, ()>, Child) {
    let mut child = Command::new(oshell_binary())
        .current_dir(cwd)
        .args(extra_arguments)
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .expect("start MCP server");
    let stdin = child.stdin.take().expect("MCP stdin");
    let stdout = child.stdout.take().expect("MCP stdout");
    let client = ().serve((stdout, stdin)).await.expect("initialize MCP client");
    (client, child)
}

async fn call_tool(peer: &Peer<RoleClient>, name: &str, arguments: Value) -> CallToolResult {
    let arguments: JsonObject = arguments.as_object().cloned().expect("object arguments");
    peer.call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(arguments))
        .await
        .expect("tool call")
}

fn assert_tool_ok(result: CallToolResult) {
    assert_ne!(result.is_error, Some(true), "{result:#?}");
    assert!(result.structured_content.is_some(), "{result:#?}");
}

async fn wait_for_file(path: &Path) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn write_executable(path: &Path, source: &str) {
    fs::write(path, source).expect("write executable");
    let mut permissions = fs::metadata(path).expect("script metadata").permissions();
    use std::os::unix::fs::PermissionsExt;
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("make executable");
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
