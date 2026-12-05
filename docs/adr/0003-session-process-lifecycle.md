# ADR-0003: Session and Process Lifecycle

- 状态：已接受
- 日期：2026-12-05

## 决策

- 每个 Session 拥有一个 FIFO 执行 worker；同一 Session 一次只执行一个请求。
- 不同 Session 由全局 semaphore 限制并发，默认上限为 8。
- Session 状态为 `active → closing → closed`。关闭会取消 queued/running 请求、
  清理进程组和 artifact，然后移除 Session。
- Oshell 只记录自身启动的 process group。`process.list`、`process.inspect` 和
  `process.kill` 使用 opaque `ProcessHandle`，不接受任意 OS PID。
- SIGTERM 是默认终止信号；`force=true` 使用 SIGKILL。
- Engine 持有 `Arc<dyn ProcessRunner>` 和 `Arc<dyn PrimitiveRunner>`，可被多个
  独立 Session worker 安全复用。

## 不变量

- 不允许在 process worker 之外直接对 Session cwd/env/transaction 做并发修改。
- queued cancel 不得启动进程；running cancel 必须终止并 reap 全部 process group。
- 关闭 Session 后不得留下可执行请求、子进程或 artifact 目录。
