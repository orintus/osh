# Milestone: 0.2.0-alpha.4 — Session, Protocol v2, and MCP

- 状态：累计实现和双平台门禁完成，已冻结为 `0.2.0-alpha.4`
- 起始基线：已冻结的 `0.2.0-alpha.1`

## Alpha.2：Session/Process Lifecycle

- SessionManager、SessionId、RequestId、opaque ProcessHandle。
- 每 Session FIFO worker；跨 Session 并行。
- ProcessRegistry 记录 Oshell-owned process group。
- `process.list`、`process.inspect`、`process.kill`。
- Session close、timeout、kill 和断连共用取消/清理路径。

## Alpha.3：Protocol v2

- `PROTOCOL_VERSION = 2`，无隐式 Session。
- `session.create`、`session.list`、`session.close`、`execute`、`cancel`。
- bounded concurrency，默认 8。
- `session.created`、`execution.accepted/started/finished/cancelled`、
  `process.started/exited`、`session.closed` 事件。
- v1 返回 `unsupported_protocol_version`。

## Alpha.4：MCP

- 官方 `rmcp 3.12.1`，MCP `2026-07-28`，stdio-only。
- 专用文件、执行、session、事务、cancel 和 process tools。
- 每个 MCP 进程一个继承 CLI policy 的 Session。

## 自动化证据

- workspace tests：76 passed；7 个人工 Alpha 场景由验收脚本显式执行。
- lifecycle 测试：跨 Session 并行、同 Session FIFO、queued/running cancel、
  session close 和 terminal-once 事件。
- protocol 测试：v1 拒绝、并发、FIFO、取消竞态和事件顺序。
- MCP 测试：官方 rmcp client、tools/list、全部工具域、process kill、cancel、
  artifact 回读和 managed 路径拒绝。

## 冻结条件

- macOS arm64：完整 `scripts/acceptance.sh` 10 轮通过，release binary
  3.22 MiB，fd 保持 `9 → 9`，无子进程/PTY 残留。
- Linux arm64 Debian 13.7（Lima `build-dev`）：完整 10 轮通过，fd 保持
  `9 → 9`，release binary 3.69 MiB，短驻 RSS 约 5.3 MiB。
- 冻结标签：`v0.2.0-alpha.4`。
