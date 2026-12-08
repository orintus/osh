# Dual-Mode Shell Engine Architecture

## 1. 定位

Osh 是纯执行内核，为 AI Agent、自动化程序和人类调试提供统一能力。它不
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
             │    osh-cli     │  组合根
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
       │        ┌──────▼──────┐         │
       │        │  osh-shell  │         │
       │        │   job table │         │
       │        └──────┬──────┘         │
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

`osh-protocol` 是稳定的编译期边界。Runtime 实现协议中的 OS-facing traits，
Engine 与 Primitives 不直接依赖具体进程或 PTY 实现。

Terminal profile 的作业控制由三部分组成：`osh-shell` 保存用户可见的 job
状态；Runtime 负责单一管道进程组、`tcsetpgrp`、停止/继续状态和最终 reap；
`ProcessRegistry` 只暴露 Osh 自己启动的 opaque process handle 与 request
映射。REPL 不直接操作系统 PID。

结构化操作不经过 `osh-parser`：schema-bound 请求由协议层校验并直接构造
Execution IR。这一路径是 AI 的主路径。

首版平台承诺是 macOS 和 Linux。Windows 后置，但协议和 Engine 不依赖 Unix
专有概念；signal、process group、PTY、executable resolution、path 和权限均
通过 platform adapter 隔离。Windows 后续实现应使用 Job Objects、ConPTY 和
Windows executable resolver，而不是向核心添加条件分支。

## 4. 规划目录

```text
osh/
├── Cargo.toml
├── PROJECT_CONTEXT.md
├── AGENTS.md
├── docs/
│   ├── adr/
│   ├── architecture/
│   └── compatibility/
└── crates/
    ├── osh-protocol/
    │   └── src/
    │       ├── lib.rs
    │       ├── ir.rs
    │       ├── request.rs
    │       ├── result.rs
    │       ├── event.rs
    │       ├── policy.rs
    │       └── traits.rs
    ├── osh-parser/          # Rust-native POSIX compatibility parser
    │   └── src/
    │       ├── lib.rs
    │       ├── lexer.rs
    │       ├── ast.rs
    │       ├── posix.rs
    │       ├── expansion.rs
    │       └── lower.rs
    ├── osh-engine/
    │   └── src/
    │       ├── lib.rs
    │       ├── engine.rs
    │       ├── resolver.rs
    │       ├── session.rs
    │       ├── pipeline.rs
    │       └── interpreter.rs
    ├── osh-primitives/
    │   └── src/
    │       ├── lib.rs
    │       ├── fs.rs
    │       ├── search.rs
    │       ├── process.rs
    │       └── transaction.rs
    ├── osh-runtime/
    │   └── src/
    │       ├── lib.rs
    │       ├── process.rs
    │       ├── pty.rs
    │       ├── environment.rs
    │       ├── sanitizer.rs
    │       ├── guard.rs
    │       └── signal.rs
    ├── osh-shell/
    │   └── src/
    │       └── lib.rs       # jobs, state and interactive orchestration
    ├── osh-mcp/
    │   └── src/
    │       ├── lib.rs
    │       ├── protocol.rs
    │       ├── tools.rs
    │       └── server.rs
    └── osh-cli/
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

- `osh -c '<SOURCE>'`：每次创建临时 session，是 POSIX 文本入口。
- `osh`：交互式 REPL；不得维护一套不同语言或执行语义。
- `serve --stdio`：原生消费者持有长期子进程，请求和结果按行封装。
- `osh --mcp`：每个 MCP 客户端映射到明确 session；不得使用进程级隐式
  全局状态。

stdio 协议需要支持请求 id、取消、并发上限、事件顺序和关闭握手。其版本与
结构化结果版本分别演进。

当前 v2 协议每行一个带 `type` 的 JSON 对象。没有隐式 session；客户端先创建
session，再提交执行请求：

```json
{"protocol_version":2,"type":"request","id":"create-1","method":"session.create","params":{"cwd":"."}}
{"protocol_version":2,"type":"request","id":"request-1","method":"execute","params":{"session_id":"session-1","request":{"mode":"posix","source":"printf hello"}}}
```

取消请求使用独立 frame：

```json
{"protocol_version":2,"type":"cancel","id":"cancel-1","session_id":"session-1","request_id":"request-1"}
```

响应和生命周期事件可交错，事件由连接级单调 `seq` 排序：

```json
{"type":"event","protocol_version":2,"seq":1,"event":"execution.started","session_id":"session-1","request_id":"request-1"}
{"type":"response","protocol_version":2,"id":"request-1","result":{"protocol_version":2,"ok":true}}
```

同一 session 严格 FIFO；不同 session 可在
`--max-concurrent-requests` 上限内并行。控制请求和 process 操作绕过 mutation
队列。v1 客户端返回稳定的 `unsupported_protocol_version`；不得静默降级。

## 8. Session builtins

`cd`、`pwd`、`export` 和 `unset` 是操作 Session 的原生 builtin。POSIX 文本经过 parser
和 lowering 后生成 `StageCommand::Builtin`，结构化请求直接生成同一 IR 节点，
因此两个入口共享相同语义和持久状态。

当前限制：

- builtin 必须是单个命令，不能进入管道。
- builtin 暂不支持文件重定向。
- 结构化结果通过 `data` 返回 cwd 或导出的 key；不返回环境变量值。

### Typed primitives

`osh-primitives` 通过 `PrimitiveRunner` 接入 Engine，Engine 不直接依赖文件
系统或搜索库。当前结构化操作包括：

- `fs.read`：UTF-8/二进制检查、行范围、行数和字节预算。
- `code.search`：regex、glob、`.gitignore`、上下文行和结果上限。
- `fs.patch`：唯一精确替换或单文件 unified diff、可选 SHA-256 前置校验、
  权限保留和同目录原子替换；多文件、创建、删除、重命名和二进制补丁不在该
  原语内执行。
- `fs.write`：创建新文件或完整替换文件，支持 create-only 与可选 SHA-256
  前置校验，并沿用 UTF-8、大小限制、权限保留和原子替换规则。
- `fs.delete`：删除普通文件；目录删除不在当前切片内。
- `fs.mkdir`：创建单层目录；父目录必须存在，递归创建尚未开放。
- `fs.move`：移动普通文件；覆盖目标需显式开启，目录移动尚未开放。
- `fs.copy`：原子复制普通文件；覆盖目标需显式开启，目录复制尚未开放。
- `fs.stat` / `fs.list`：只读元数据和目录枚举；列表默认单层、排除隐藏项并限制
  最大条目数。

只读原语可以作为混合管道首阶段，通过 `bytes` 通道连接后续外部命令。
`fs.patch`、`fs.write`、`fs.delete`、`fs.mkdir`、`fs.move`、`fs.copy` 和 session builtin 仍只能单独执行。
写操作使用原子替换，并在活动事务内自动登记旧值；回滚会恢复旧文件、恢复
已删除文件，或删除事务中新创建的文件。

## 9. 安全边界

结构化原语不等于自动安全。所有调用至少经过：

1. 参数 schema 校验。
2. cwd 和路径边界解析。
3. capability 与风险判定。
4. 资源上限与取消检查。
5. 子进程组和文件句柄清理。

Osh 提供两种策略配置，但只有一套执行语义：

- `local`：面向直接使用 Osh 的本地用户，默认沿用当前用户的 OS 权限，
  行为接近 Bash。
- `managed`：面向自动化和受限运行，显式配置 workspace root、capability、
  和控制面路径检查。

交互 REPL 可以请求人类审批。非交互 `managed` 入口在缺少授权时必须失败关闭，
不能隐式升级权限。上游消费者可以提供更严格的策略，Osh 自身仍保留独立
guard，形成纵深防御。

当前 managed 边界是**协作式策略**：原生 Primitive 和重定向执行严格路径检查；
显式授予 `ExecuteCommand` 的外部进程仍拥有当前 OS 用户的权限，尚不是 OS 级
沙箱。网络策略、运行时审批和强制沙箱属于后续平台层。

### 环境启动

Osh 默认不读取 `.bashrc`、`.profile`、`.zshrc` 或插件启动脚本。

- `local` 继承调用进程的环境，并允许通过 `osh` 自身配置或显式命令改变
  当前 session。
- `managed` 只继承显式 allowlist 中的变量；请求可以增加经过 schema 校验的
  环境覆盖。
- 初始化脚本必须由调用方显式执行，或作为明确配置加载，不能产生隐式副作用。

## 10. 交互与 PTY

`0.3.0` 起，执行 I/O 由前端选择的 profile 决定，而不是由命令名决定。完整
决策见 [ADR-0007](../adr/0007-human-shell-execution-profiles.md)。

### Captured profile

- 用于 JSON、stdio、MCP 和自动化请求。
- stdin 默认关闭，只在显式提供数据时开放。
- stdout/stderr 捕获、限额、截断和 artifact 写入。
- 使用稳定超时、取消和 `interactive_required` 语义。

### HumanTerminal profile

- 用于 Human REPL。
- 独立外部程序默认直接连接终端并实时输出。
- stdin/stdout/stderr 在未重定向时继承终端。
- 统一处理前台进程组、Ctrl-C、Ctrl-Z、窗口尺寸、信号转发和终端恢复。
- 前台交互作业不继承 Captured profile 的普通命令超时。
- builtin 和 structured primitive 仍是原生 Osh 操作。

HumanTerminal 不允许通过 `vim`、`npm`、`ls` 等命令白名单逐步选择行为。管道、
重定向和后台作业由同一执行计划描述；需要终端但无法获得终端的操作必须明确
失败，不能静默挂起到超时。

两个 profile 共享语言语义、Session、权限、进程登记、取消和清理规则，但
故意使用不同的输入、输出和超时策略。Human REPL 的终端输出默认不自动成为
artifact，需要结构化捕获时应使用 Captured profile。

Fish 是 Human REPL 的交互质量基准，不是配置或脚本兼容目标。Osh 不加载
fish、Zsh 或 Bash 的配置与插件。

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
- `tx.preview` 只读比较快照和当前文件，输出待提交路径与文本 unified diff；
  二进制、超大文件和输出预算耗尽会明确标记省略或截断。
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

结果具体字段在 Alpha.1 冻结为 v1；Alpha.3 起使用显式 v2 线协议。v1 请求在
v2 server 上返回迁移错误，不再静默兼容。

退出语义分两层：

- `osh -c` 对外部命令保留 `0–255` 退出码；被信号终止时使用
  `128 + signal`。脚本和 CI 可以继续按传统 Shell 语义判断。
- 结构化结果同时返回稳定的 error category、detail 和 operation id。
  Parser、权限拒绝、超时等 Osh 自身失败使用独立稳定码。
- `serve --stdio` 和 MCP 遇到单次命令失败时返回失败结果，不退出长期服务。

## 13. 实施状态

1. Alpha.1：CLI、REPL、PTY、结构化原语、混合管道和事务。
2. Alpha.2：Session/Process lifecycle、opaque process handles 和清理链路。
3. Alpha.3：Protocol v2、取消、跨 session 并发和生命周期事件。
4. Alpha.4：官方 `rmcp` MCP stdio adapter。

后续切片处理 ANSI/CR 净化、`interactive_required`、更多 Primitive 和 Bash
兼容项。每个切片必须同时提供协议级、Engine 级和端到端测试。

## 14. 架构门禁

- `osh-protocol` 不依赖任何其他 Osh crate、Tokio 或 OS 进程 API。
- `osh-parser` 只处理 POSIX 文本，纯解析/降级，不做文件、网络或进程 IO。
- `osh-engine` 不依赖 CLI、MCP、具体 PTY 或具体二进制。
- `osh-primitives` 不依赖 CLI、MCP 或传输层。
- `osh-cli` 是唯一生产组合根。
- 结构化请求不得先序列化为自定义文本再解析。
- 架构测试通过 `cargo metadata` 和源码扫描阻止反向依赖。
- POSIX conformance tests 必须独立于系统 Bash；仅开发对照测试可以调用 Bash。
