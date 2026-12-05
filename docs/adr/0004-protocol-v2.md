# ADR-0004: Stdio Protocol v2

- 状态：已接受
- 日期：2026-12-05
- 取代：Alpha.1 stdio 线格式

## 决策

- `PROTOCOL_VERSION = 2`，继续使用 newline-delimited JSON。
- 客户端帧为 `request` 或 `cancel`；请求方法为 `session.create`、
  `session.list`、`session.close` 和 `execute`。
- v2 没有隐式 Session；执行前必须显式创建 Session。
- 服务端帧为 `response`、`error` 或 `event`。事件使用连接级单调 `seq`。
- 同一 Session FIFO；不同 Session 可并行。全局并发由
  `--max-concurrent-requests` 控制。
- `cancel` 只引用 request id，返回 `accepted`、`already_finished` 或
  `unknown_request`。
- 每个执行恰好产生一次完成或取消 terminal event；完整输出仍由最终 result
  和 artifact 返回，不在 v2 中实现 stdout/stderr chunk streaming。

## 兼容性

v2-only 是显式破坏性变更。v1 客户端收到
`unsupported_protocol_version`，hint 指向 Alpha.1 或 v2 迁移。
