# Dual-Mode Shell Engine Architecture

## 1. 定位

Oshell 是纯执行内核，为 AI Agent、自动化程序和人类调试提供统一能力。它不
绑定模型，也不实现任务规划。

AI-first 是最高设计原则，优先级与验证方式见
[ADR-0002](../adr/0002-ai-first-decision-order.md)。AI 执行正确率、往返次数、
上下文成本和延迟优先于人类可读性。

## 2. 核心不变量

1. 结构化请求直接校验为 Execution IR；只有 POSIX 文本进入 parser。
2. 所有执行类型由同一个 Engine 调度。
3. 结构化原语和外部命令可以混合使用。
4. 生产环境不启动系统 Shell。
5. 结构化结果是权威结果，文本输出是渲染视图。
6. 一次性调用与长驻会话共享相同语义。
7. 未实现能力显式失败，不降级为不可控执行。

## 3. 逻辑架构

```text
                ┌──────────────┐
                │ CLI / REPL   │
                ├──────────────┤
                │ stdio server │
                ├──────────────┤
                │ MCP adapter  │
                └──────┬───────┘
                       │ protocol requests
             ┌─────────▼─────────┐
             │    oshell-cli     │  组合根
             └─────────┬─────────┘
                       │
       ┌───────────────┼────────────────┐
       │               │                │
┌──────▼──────┐ ┌──────▼──────┐ ┌───────▼────────┐
│  language   │ │   engine    │ │   primitives   │
│POSIX parser │ │ schedule    │ │ fs/search/tx   │
│ AST → IR    │ │ interpret   │ │ typed builtins │
└──────┬──────┘ └──────┬──────┘ └───────┬────────┘
       │               │                │
       └───────────────┼────────────────┘
                       │ contracts
             ┌─────────▼─────────┐
             │     protocol      │
             │ IR/result/events  │
             │ traits/policy     │
             └─────────┬─────────┘
                       │
             ┌─────────▼─────────┐
             │      runtime      │
             │ process/pty/env   │
             │ sanitizer/guard   │
             └─────────┬─────────┘
                       │
                    macOS/Linux
```

`oshell-protocol` 是稳定的编译期边界。Runtime 实现协议中的 OS-facing traits，
Engine 与 Primitives 不直接依赖具体进程或 PTY 实现。

结构化操作不经过 `oshell-parser`：schema-bound 请求由协议层校验并直接构造
Execution IR。这一路径是 AI 的主路径。

首版平台承诺是 macOS 和 Linux。Windows 后置，但协议和 Engine 不依赖 Unix
专有概念；signal、process group、PTY、executable resolution、path 和权限均
通过 platform adapter 隔离。Windows 后续实现应使用 Job Objects、ConPTY 和
Windows executable resolver，而不是向核心添加条件分支。

## 4. 规划目录

```text
oshell/
├── Cargo.toml
├── PROJECT_CONTEXT.md
├── AGENTS.md
├── docs/
│   ├── adr/
│   ├── architecture/
│   └── compatibility/
└── crates/
    ├── oshell-protocol/
    │   └── src/
    │       ├── lib.rs
    │       ├── ir.rs
    │       ├── request.rs
    │       ├── result.rs
    │       ├── event.rs
    │       ├── policy.rs
    │       └── traits.rs
    ├── oshell-parser/          # Rust-native POSIX compatibility parser
    │   └── src/
    │       ├── lib.rs
    │       ├── lexer.rs
    │       ├── ast.rs
    │       ├── posix.rs
    │       ├── expansion.rs
    │       └── lower.rs
    ├── oshell-engine/
    │   └── src/
    │       ├── lib.rs
    │       ├── engine.rs
    │       ├── resolver.rs
    │       ├── session.rs
    │       ├── pipeline.rs
    │       └── interpreter.rs
    ├── oshell-primitives/
    │   └── src/
    │       ├── lib.rs
    │       ├── fs.rs
    │       ├── search.rs
    │       ├── process.rs
    │       └── transaction.rs
    ├── oshell-runtime/
    │   └── src/
    │       ├── lib.rs
    │       ├── process.rs
    │       ├── pty.rs
    │       ├── environment.rs
    │       ├── sanitizer.rs
    │       ├── guard.rs
    │       └── signal.rs
    ├── oshell-mcp/
    │   └── src/
    │       ├── lib.rs
    │       ├── protocol.rs
    │       ├── tools.rs
    │       └── server.rs
    └── oshell-cli/
        └── src/
            ├── main.rs
            ├── lib.rs
            ├── app.rs
            ├── run.rs
            ├── serve.rs
            ├── repl.rs
            ├── output.rs
            └── error.rs
```

目录反映职责，不要求第一阶段全部创建。创建 Empty module 不算完成，只有行为
与测试存在时才增加模块。

## 5. Execution IR

逻辑模型如下，具体 Rust 类型在实现第一个切片时确定：

```text
Program
├── statements
├── session mutations
└── source mode (structured request / POSIX)

Statement
└── Pipeline
    ├── stages
    ├── connectors
    └── redirects

Stage
├── PrimitiveInvocation { name, typed arguments }
└── ExternalInvocation  { executable, argv, env, cwd, redirections }
```

关键规则：

- POSIX 文本先解析为 AST，再降低为 IR；不能边解析边启动进程。
- 结构化请求按 schema 校验后直接构造同一 IR，不经过文本 parser。
- 外部命令保存 executable 和 argv，不保存待交给 Shell 的拼接字符串。
- CLI、REPL、stdio server 和 MCP 都只生成协议请求。
- `cd`、`export` 和事务操作建模为显式 session effect。

`Program` 由多个 `Statement` 组成，语句之间使用 `Always`、`And`、`Or`
连接器。Engine 顺序执行语句，并用上一条命令的退出状态决定短路。当前取消和
超时预算仍按语句执行，尚未合并为整个 Program 的共享 deadline。

## 6. 混合执行与流类型

同一 Pipeline 可以连接结构化原语和外部二进制。第一阶段只要求两种 payload：

- `Value`：结构化 JSON 值。
- `Bytes`：用于传统命令的标准字节流。

Primitive 输出明确分为：

- `data`：保留给 AI 的结构化结果，只在最终阶段返回。
- `bytes`：进入下一外部阶段的原始字节，不包含人类行号等展示装饰。
- `stdout`：人类终端展示和最终输出，可应用上下文预算。

当前支持一个只读 Primitive 作为首阶段，后接一个或多个外部命令。`fs.patch`
等副作用 Primitive、builtin 和“外部命令 → Primitive”仍不允许进入混合管道。
后续 stdin-aware Primitive 再开放反向连接。禁止不经声明地把 `data` JSON
字符串化后传给外部工具。

外部管道支持 `2>&1`：stderr 与 stdout 指向同一个 OS pipe 或同一个输出文件，
因此可以正确进入后续外部阶段。其他通用 fd 复制仍未实现。

Heredoc 支持字面 `<<EOF ... EOF`，正文可作为首个外部阶段的 stdin。当前不做
变量展开、`<<-` 或结构化原语 heredoc。

## 7. Session 与传输

Session 至少拥有：

- session id 和隔离的 cwd/env
- 最近退出码
- 活动事务和资源引用
- 权限/资源限制快照
- 取消和关闭生命周期

传输模型：

- `oshell -c '<SOURCE>'`：每次创建临时 session，是 POSIX 文本入口。
- `oshell`：交互式 REPL；不得维护一套不同语言或执行语义。
- `serve --stdio`：原生消费者持有长期子进程，请求和结果按行封装。
- `oshell --mcp`：每个 MCP 客户端映射到明确 session；不得使用进程级隐式
  全局状态。

stdio 协议需要支持请求 id、取消、并发上限、事件顺序和关闭握手。其版本与
结构化结果版本分别演进。

当前 v1 最小协议每行一个对象：

```json
{"id":"request-1","request":{"mode":"posix","source":"printf hello"}}
```

结构化 builtin 使用 schema-bound 操作对象：

```json
{"id":"request-2","request":{"mode":"structured","operation":{"op":"cd","path":"crates"}}}
```

Typed primitive 使用同一 operation 字段：

```json
{"id":"read","request":{"mode":"structured","operation":{"op":"fs_read","path":"src/main.rs","start_line":1,"max_lines":200}}}
{"id":"search","request":{"mode":"structured","operation":{"op":"code_search","pattern":"TODO","path":".","glob":"*.rs","context_lines":2}}}
{"id":"patch","request":{"mode":"structured","operation":{"op":"fs_patch","path":"src/main.rs","edits":[{"old_text":"old","new_text":"new"}]}}}
```

混合管道使用独立 stage schema：

```json
{
  "mode": "pipeline",
  "stages": [
    {
      "type": "primitive",
      "operation": {"op": "fs_read", "path": "Cargo.toml"}
    },
    {
      "type": "external",
      "executable": "head",
      "arguments": ["-n", "20"]
    }
  ]
}
```

成功响应：

```json
{"id":"request-1","result":{"protocol_version":1,"ok":true}}
```

请求无效时返回：

```json
{"error":{"code":"invalid_request","message":"..."}}
```

完整 `result` 使用统一结构化结果。当前协议顺序处理请求；取消、并发和事件流
属于后续扩展，不影响每行封装的稳定边界。

## 8. Session builtins

`cd`、`pwd` 和 `export` 是操作 Session 的原生 builtin。POSIX 文本经过 parser
和 lowering 后生成 `StageCommand::Builtin`，结构化请求直接生成同一 IR 节点，
因此两个入口共享相同语义和持久状态。

当前限制：

- builtin 必须是单个命令，不能进入管道。
- builtin 暂不支持文件重定向。
- `export` 只支持 `NAME=VALUE`，暂不支持 `unset`。
- 结构化结果通过 `data` 返回 cwd 或导出的 key；不返回环境变量值。

### Typed primitives

`oshell-primitives` 通过 `PrimitiveRunner` 接入 Engine，Engine 不直接依赖文件
系统或搜索库。当前结构化操作包括：

- `fs.read`：UTF-8/二进制检查、行范围、行数和字节预算。
- `code.search`：regex、glob、`.gitignore`、上下文行和结果上限。
- `fs.patch`：唯一精确替换、可选 SHA-256 前置校验、权限保留和同目录原子
  替换。

只读原语可以作为混合管道首阶段，通过 `bytes` 通道连接后续外部命令。
`fs.patch` 和 session builtin 仍只能单独执行。`fs.patch` 使用原子写入，并
在活动事务内自动登记旧文件快照。

## 9. 安全边界

结构化原语不等于自动安全。所有调用至少经过：

1. 参数 schema 校验。
2. cwd 和路径边界解析。
3. capability 与风险判定。
4. 资源上限与取消检查。
5. 子进程组和文件句柄清理。

Oshell 提供两种策略配置，但只有一套执行语义：

- `local`：面向直接使用 Oshell 的本地用户，默认沿用当前用户的 OS 权限，
  行为接近 Bash。
- `managed`：面向自动化和受限运行，显式配置 workspace root、capability、
  和控制面路径检查。

交互 REPL 可以请求人类审批。非交互 `managed` 入口在缺少授权时必须失败关闭，
不能隐式升级权限。上游消费者可以提供更严格的策略，Oshell 自身仍保留独立
guard，形成纵深防御。

当前 managed 边界是**协作式策略**：原生 Primitive 和重定向执行严格路径检查；
显式授予 `ExecuteCommand` 的外部进程仍拥有当前 OS 用户的权限，尚不是 OS 级
沙箱。网络策略、运行时审批和强制沙箱属于后续平台层。

### 环境启动

Oshell 默认不读取 `.bashrc`、`.profile`、`.zshrc` 或插件启动脚本。

- `local` 继承调用进程的环境，并允许通过 `oshell` 自身配置或显式命令改变
  当前 session。
- `managed` 只继承显式 allowlist 中的变量；请求可以增加经过 schema 校验的
  环境覆盖。
- 初始化脚本必须由调用方显式执行，或作为明确配置加载，不能产生隐式副作用。

## 10. 交互与 PTY

交互能力是 Bash 能力覆盖的一部分，但不能成为自动化调用的默认副作用。

- 结构化请求和自动化 session 默认使用管道，stdin 只在显式提供数据时开放。
- PTY 必须通过请求字段或 CLI 参数显式申请。
- 本地人类入口在 stdout/stdin 是终端时可以自动继承 TTY。
- 缺少必需输入并检测到交互阻塞时，返回 `interactive_required` 和可执行的
  非交互替代建议。
- PTY 后端与管道后端共享 Engine、Session、取消、超时、权限和结果契约。

## 11. 文件事务

事务是 Session 状态，不存在隐式的“每条命令自动全盘备份”。

```text
tx.begin
→ native write snapshots automatically
→ optional declared external-command paths
→ tx.commit | tx.rollback
```

规则：

- 只有显式 `tx.begin` 创建事务边界。
- 活动事务内，支持事务的原生写原语自动登记旧值，不需要调用者逐文件声明。
- 当前已自动登记 `fs.patch` 的目标文件；尚未实现外部命令影响路径声明。
- 外部命令只有在结构化请求中声明受影响路径时才纳入事务；未声明的副作用
  必须报告为不可回滚，不能伪装成已保护。
- 路径冲突、快照失败和空间不足必须让事务进入不可继续状态并失败关闭。
- `tx.commit` 释放快照；`tx.rollback` 只恢复已登记路径。
- 事务不能跨越无法证明的任意外部系统副作用，例如远端 API 写入。

## 12. 结果契约

结果至少表达：

- 协议版本和可选 session id
- 成功/失败分类与退出码
- cwd、耗时和截断状态
- 结构化 output
- stdout/stderr 数据及各自截断状态
- session effects 和副作用摘要
- 机器可读 error code、message 与 hint

结构化输出默认受 token/字节预算约束。超过预算时：

- 返回保留高信号信息的 head 与 tail。
- 返回原始字节数、行数、截断位置和策略。
- 将完整 stdout/stderr 保存为 session 临时产物，提供不透明 handle、哈希和
  可读取范围；不得把原始产物路径当作跨越授权边界的凭证。
- 允许 AI 用 range 或 tail 操作继续读取，不必重新执行有副作用的命令。

本地人类终端可以实时显示完整输出。人类渲染不受结构化预算约束，但底层
Engine 仍应执行资源上限。

结果具体字段在首个纵向切片中冻结为 v1。此后只做向后兼容扩展。

退出语义分两层：

- `oshell -c` 对外部命令保留 `0–255` 退出码；被信号终止时使用
  `128 + signal`。脚本和 CI 可以继续按传统 Shell 语义判断。
- 结构化结果同时返回稳定的 error category、detail 和 operation id。
  Parser、权限拒绝、超时等 Oshell 自身失败使用独立稳定码。
- `serve --stdio` 和 MCP 遇到单次命令失败时返回失败结果，不退出长期服务。

## 13. 实施顺序

1. 定义 v1 结构化请求、结果、IR 和错误分类。
2. 实现 `oshell -c` 所需的临时 session、简单外部命令执行、超时、输出捕获
   和进程组清理。
3. 实现 `serve --stdio` 最小闭环。
4. 接入结构化请求与 POSIX 前端的共享 IR。
5. 实现只读 Primitive → 外部命令的混合流适配，并继续扩展 stdin-aware
   Primitive 与重定向。
6. 实现结构化原语与事务。
7. 逐步增加 POSIX 展开、控制流、函数和 Bash 能力矩阵项。
8. 接入 MCP 和交互 REPL，复用已完成内核。

每个切片必须同时提供协议级、Engine 级和端到端测试。

## 14. 架构门禁

- `oshell-protocol` 不依赖任何其他 Oshell crate、Tokio 或 OS 进程 API。
- `oshell-parser` 只处理 POSIX 文本，纯解析/降级，不做文件、网络或进程 IO。
- `oshell-engine` 不依赖 CLI、MCP、具体 PTY 或具体二进制。
- `oshell-primitives` 不依赖 CLI、MCP 或传输层。
- `oshell-cli` 是唯一生产组合根。
- 结构化请求不得先序列化为自定义文本再解析。
- 架构测试通过 `cargo metadata` 和源码扫描阻止反向依赖。
- POSIX conformance tests 必须独立于系统 Bash；仅开发对照测试可以调用 Bash。
