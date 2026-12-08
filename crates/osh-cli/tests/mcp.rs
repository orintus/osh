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
        "osh_fs_read",
        "osh_code_search",
        "osh_fs_patch",
        "osh_fs_write",
        "osh_fs_delete",
        "osh_fs_mkdir",
        "osh_fs_move",
        "osh_fs_copy",
        "osh_fs_stat",
        "osh_fs_list",
        "osh_output_read",
        "osh_output_tail",
        "osh_execute",
        "osh_session_info",
        "osh_pwd",
        "osh_cd",
        "osh_export",
        "osh_unset",
        "osh_tx_begin",
        "osh_tx_commit",
        "osh_tx_preview",
        "osh_tx_rollback",
        "osh_cancel",
        "osh_process_list",
        "osh_process_inspect",
        "osh_process_kill",
    ] {
        assert!(names.contains(expected), "missing {expected}: {names:#?}");
    }

    let peer = client.peer().clone();
    assert_tool_ok(call_tool(&peer, "osh_fs_read", json!({"path": "sample.txt"})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_code_search",
            json!({"pattern": "before", "path": ".", "glob": "*.txt"}),
        )
        .await,
    );
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_write",
            json!({
                "path": "created.txt",
                "content": "created\n",
                "create_only": true
            }),
        )
        .await,
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("created.txt")).expect("created file"),
        "created\n"
    );
    assert_tool_ok(call_tool(&peer, "osh_fs_delete", json!({"path": "created.txt"})).await);
    assert!(!directory.path().join("created.txt").exists());
    assert_tool_ok(call_tool(&peer, "osh_fs_mkdir", json!({"path": "created-dir"})).await);
    assert!(directory.path().join("created-dir").is_dir());
    fs::write(directory.path().join("move-source.txt"), "move me\n").expect("move source");
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_move",
            json!({"source": "move-source.txt", "destination": "move-target.txt"}),
        )
        .await,
    );
    assert!(!directory.path().join("move-source.txt").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("move-target.txt")).expect("moved file"),
        "move me\n"
    );
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_copy",
            json!({"source": "move-target.txt", "destination": "copy-target.txt"}),
        )
        .await,
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("move-target.txt")).expect("move source remains"),
        "move me\n"
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("copy-target.txt")).expect("copied file"),
        "move me\n"
    );
    let stat = call_tool(&peer, "osh_fs_stat", json!({"path": "copy-target.txt"})).await;
    assert_ne!(stat.is_error, Some(true), "{stat:#?}");
    assert_eq!(
        stat.structured_content.as_ref().expect("stat")["data"]["kind"],
        "file"
    );
    assert_tool_ok(stat);
    let list = call_tool(
        &peer,
        "osh_fs_list",
        json!({"path": ".", "recursive": false}),
    )
    .await;
    assert_ne!(list.is_error, Some(true), "{list:#?}");
    assert!(
        list.structured_content.as_ref().expect("list")["data"]["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .any(|entry| entry["path"] == "copy-target.txt")
    );
    assert_tool_ok(list);
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_patch",
            json!({
                "path": "sample.txt",
                "edits": [{"old_text": "before", "new_text": "after"}]
            }),
        )
        .await,
    );
    fs::write(directory.path().join("unified.txt"), "one\ntwo\nthree\n").expect("unified file");
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_patch",
            json!({
                "path": "unified.txt",
                "unified_diff": "--- a/unified.txt\n+++ b/unified.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
            }),
        )
        .await,
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("unified.txt")).expect("unified patched file"),
        "one\nTWO\nthree\n"
    );
    assert_tool_ok(call_tool(&peer, "osh_execute", json!({"source": "printf hello"})).await);
    assert_tool_ok(call_tool(&peer, "osh_session_info", json!({})).await);
    assert_tool_ok(call_tool(&peer, "osh_pwd", json!({})).await);
    assert_tool_ok(call_tool(&peer, "osh_cd", json!({"path": "sub"})).await);
    assert_tool_ok(call_tool(&peer, "osh_cd", json!({"path": ".."})).await);
    assert_tool_ok(call_tool(&peer, "osh_export", json!({"key": "MODE", "value": "test"})).await);
    assert_tool_ok(call_tool(&peer, "osh_unset", json!({"key": "MODE"})).await);

    assert_tool_ok(call_tool(&peer, "osh_tx_begin", json!({})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_patch",
            json!({
                "path": "sample.txt",
                "edits": [{"old_text": "after", "new_text": "rolled"}]
            }),
        )
        .await,
    );
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_write",
            json!({
                "path": "transaction-new.txt",
                "content": "temporary\n",
                "create_only": true
            }),
        )
        .await,
    );
    fs::write(directory.path().join("restored.txt"), "restore me\n").expect("restore file");
    assert_tool_ok(call_tool(&peer, "osh_fs_delete", json!({"path": "restored.txt"})).await);
    assert_tool_ok(call_tool(&peer, "osh_fs_mkdir", json!({"path": "transaction-dir"})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_write",
            json!({
                "path": "transaction-dir/nested.txt",
                "content": "nested\n",
                "create_only": true
            }),
        )
        .await,
    );
    fs::write(directory.path().join("move-before.txt"), "before move\n").expect("move snapshot");
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_move",
            json!({"source": "move-before.txt", "destination": "move-after.txt"}),
        )
        .await,
    );
    fs::write(directory.path().join("copy-before.txt"), "copy source\n").expect("copy source");
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_copy",
            json!({"source": "copy-before.txt", "destination": "copy-after.txt"}),
        )
        .await,
    );
    let preview = call_tool(&peer, "osh_tx_preview", json!({})).await;
    assert_ne!(preview.is_error, Some(true), "{preview:#?}");
    let preview_data = &preview.structured_content.as_ref().expect("preview")["data"];
    let preview_entries = preview_data["entries"].as_array().expect("preview entries");
    assert!(preview_entries.iter().any(|entry| {
        entry["path"] == "sample.txt"
            && entry["diff"]
                .as_str()
                .is_some_and(|diff| diff.contains("+rolled"))
    }));
    assert!(
        preview_entries
            .iter()
            .any(|entry| entry["path"] == "transaction-dir" && entry["change"] == "directory_added")
    );
    assert_tool_ok(call_tool(&peer, "osh_tx_rollback", json!({})).await);
    assert_eq!(
        fs::read_to_string(directory.path().join("sample.txt")).expect("rolled file"),
        "after\n"
    );
    assert!(!directory.path().join("transaction-new.txt").exists());
    assert!(!directory.path().join("transaction-dir").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("move-before.txt")).expect("restored move source"),
        "before move\n"
    );
    assert!(!directory.path().join("move-after.txt").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("copy-before.txt")).expect("copy source remains"),
        "copy source\n"
    );
    assert!(!directory.path().join("copy-after.txt").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("restored.txt")).expect("restored file"),
        "restore me\n"
    );
    assert_tool_ok(call_tool(&peer, "osh_tx_begin", json!({})).await);
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_fs_patch",
            json!({
                "path": "sample.txt",
                "edits": [{"old_text": "after", "new_text": "committed"}]
            }),
        )
        .await,
    );
    assert_tool_ok(call_tool(&peer, "osh_tx_commit", json!({})).await);

    let long = call_tool(
        &peer,
        "osh_execute",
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
            "osh_output_read",
            json!({"artifact_id": artifact, "max_bytes": 4096}),
        )
        .await,
    );
    assert_tool_ok(
        call_tool(
            &peer,
            "osh_output_tail",
            json!({"artifact_id": artifact, "max_bytes": 256}),
        )
        .await,
    );

    assert_tool_ok(call_tool(&peer, "osh_process_list", json!({})).await);

    let hold_peer = peer.clone();
    let hold = tokio::spawn(async move {
        call_tool(
            &hold_peer,
            "osh_execute",
            json!({
                "source": "./hold hold.ready",
                "request_id": "hold-request"
            }),
        )
        .await
    });
    wait_for_file(&directory.path().join("hold.ready")).await;
    let processes = call_tool(&peer, "osh_process_list", json!({})).await;
    assert_ne!(processes.is_error, Some(true), "{processes:#?}");
    let handle =
        processes.structured_content.as_ref().expect("process list")["processes"][0]["handle"]
            .as_str()
            .expect("process handle")
            .to_owned();
    assert_tool_ok(call_tool(&peer, "osh_process_inspect", json!({"handle": handle})).await);
    assert_tool_ok(call_tool(&peer, "osh_process_kill", json!({"handle": handle})).await);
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
            "osh_execute",
            json!({
                "source": "./hold cancel.ready",
                "request_id": "cancel-request"
            }),
        )
        .await
    });
    wait_for_file(&directory.path().join("cancel.ready")).await;
    let cancelled = call_tool(&peer, "osh_cancel", json!({"request_id": "cancel-request"})).await;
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
        "osh_fs_read",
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
    let mut child = Command::new(osh_binary())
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

fn osh_binary() -> PathBuf {
    std::env::var_os("OSH_ACCEPTANCE_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_osh")))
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
            "osh-{prefix}-{}-{timestamp}-{sequence}",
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
