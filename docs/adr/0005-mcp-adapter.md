# ADR-0005: MCP Adapter

- 状态：已接受
- 日期：2026-12-05

## 决策

- 使用官方 `rmcp 3.12.1`，实现 MCP `2026-07-28`，首版只提供 stdio transport。
- 每个 `oshell --mcp` 进程创建一个继承 CLI cwd/policy/capability 的专用 Session。
- 高频文件、搜索、patch、artifact、session、transaction、process 和 cancel
  操作使用独立强 schema tools。
- MCP tool 直接调用同一个 SessionManager/Engine/ProcessRegistry，不实现第二套
  命令语义。
- 结构化成功结果写入 MCP structured content；Oshell failure 保留
  code/message/hint，并设置 tool `isError`。
- MCP cancellation notification 映射到 Oshell request cancel。

## 范围

Alpha.4 不提供 Streamable HTTP、resources、prompts、sampling 或 elicitation。
