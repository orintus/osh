# ADR-0001: 双模式、单内核的执行架构

- 状态：已接受
- 日期：2026-12-04

## 背景

Oshell 是面向 AI Agent 和自动化程序的通用执行内核。它需要覆盖 Bash 的
非交互工作能力，同时解决传统 Shell 对模型不友好的转义、输出噪声、交互
阻塞和缺少结构化结果等问题。

Oshell 本身不承担模型推理或 Agent 编排。上游 Agent Harness 或自动化进程
可以把它作为独立二进制依赖，通过长期驻留会话调用。

## 决策

### 1. 双模式、单内核

Oshell 提供两类执行模式：

- 结构化操作协议：高频文件、搜索、进程和事务操作使用 schema-bound
  强类型请求、原生值和无转义多行字段。该模式直接构造 Execution IR，
  AI 不需要生成或解析自定义文本语法。
- POSIX 兼容前端：在 Rust 内完成词法、语法、展开和降级，覆盖非交互
  Shell 工作能力。生产执行路径不调用 `sh`、`bash` 或其他 Shell。

两类模式都转换为同一个版本化 Execution IR。结构化原语和外部命令可以出现
在同一程序、管道和持续会话中，共享：

- session、cwd、环境变量和退出状态
- 权限、审批、路径边界和资源限制
- 子进程、管道、重定向和进程组清理
- 输出净化、截断和结构化结果
- 事务和可恢复错误

不得为结构化和 POSIX 模式分别建立执行器。

### 2. 能力目标而非 Bash 实现复制

兼容目标是让 AI 和自动化程序完成 Bash 能完成的非交互任务，并以统一
conformance suite 验证结果。Bash 仅作为测试基准，不作为运行时后端。

兼容范围可以增量实现，但 AST、IR 和执行器从一开始必须为以下能力保留
扩展位置：

- 参数、引号、变量和命令替换
- glob、管道、重定向和连接符
- 顺序、条件、循环和函数
- 退出码、信号、超时和进程组清理
- 非交互任务所需的文件描述符语义

尚未实现的语法必须返回明确的结构化“不支持”错误，不能静默交给系统 Shell。

### 3. 结构化结果和人类渲染分离

Engine 的权威结果是有版本的结构化对象。JSON、交互 REPL 和 MCP 只是不同的
传输与渲染适配器。人类可读文本不能成为上层解析结果的依据。

在结构化协议流中，子进程原始 stdout/stderr 必须作为结果字段或事件传递，
不能混入协议帧。

### 4. 有状态执行入口

Oshell 提供以下入口：

- `oshell -c '<SOURCE>'`：最重要的文本入口，按 POSIX 兼容语义执行一次性
  命令并创建临时 session。
- 结构化协议入口：通过 `serve --stdio` 或后续明确设计的一次性结构化
  请求入口接收 schema-bound 请求，不经过 POSIX parser。
- `oshell`：交互式 REPL，使用同一语言前端和 Engine。
- `oshell serve --stdio`：长期驻留会话，按行收发版本化 JSON。原生二进制
  消费者优先使用此入口。
- `oshell --mcp`：MCP 适配器，映射到相同 Engine 和 Session。

`serve --stdio` 是二进制集成权威入口；MCP 不是内部执行协议。

### 5. 双安全配置，同一执行内核

Oshell 提供两种安全配置：

- `local`：本地 `oshell` 和 `oshell -c` 默认接近 Bash 的当前用户权限语义，
  允许访问当前用户本来可以访问的工作目录、网络和外部程序。
- `managed`：自动化、受限运行和嵌入式消费者显式声明 workspace root、
  capability、网络权限、资源上限和审批策略；未授权能力失败关闭。

安全配置只向 Engine 提供不同的 policy、guard 和资源限制，不得产生第二套
执行语义或 Parser。交互式入口可以请求人类审批；非交互 `managed` 入口不能
把缺少授权自动升级为允许。

### 6. 交互能力必须显式启用

Oshell 支持 PTY 和依赖终端输入的程序，包括分页器、TUI 和密码提示。但
结构化执行与自动化请求默认使用管道和受控 stdin，不继承调用者的终端。

- 本地人类入口可以自动继承 TTY。
- 结构化请求必须显式申请 PTY，或提供明确的 stdin 数据。
- 需要交互但没有申请 PTY 时，返回稳定的 `interactive_required` 错误，
  不能无限等待。

交互模式共享同一 Engine、Session、权限和结果生命周期，只改变 IO 后端。

### 7. 显式事务、自动记账

Oshell 不在每个命令前自动创建事务。只有 `tx.begin` 才开启事务边界。

- 活动事务内，`fs.patch`、事务支持的 `fs.write` 等原生写操作自动登记旧值
  和变更，不要求调用者逐个声明。
- 外部命令既可能写工作区也可以写任意外部位置，Oshell 不执行任意外部进程后
  伪造“全量可回滚”。
- 外部命令只有在请求中明确声明影响路径时，才由 Engine 在执行前登记这些
  路径；无法证明作用域时必须返回警告或拒绝进入事务。
- 事务中发生路径冲突、快照失败或磁盘不足时失败关闭。

事务状态属于 Session。`tx.commit` 丢弃快照并提交边界，`tx.rollback` 恢复
已登记路径。交互 PTY、后台进程和一次性命令遵循相同规则。

### 8. 首版平台范围

首个生产版本承诺 macOS 和 Linux。Windows 不是首版实现目标，但架构不得把
Unix 进程、PTY、路径或文件权限细节泄漏到语言、IR 和 Engine 中。

平台差异由独立 adapter 承担：

- process、signal、process group 与 cleanup
- PTY 与终端生命周期
- executable/PATH/shebang 解析
- path、symlink、permission 和 filesystem metadata
- stdin/stdout/stderr、encoding、ANSI 和换行

将来增加 Windows 时使用 Job Objects、ConPTY 和 Windows executable
resolver，不修改已有的语言和结构化结果语义。

### 9. 首个纵向切片

第一个可验收切片是原生消费者可用的最小闭环：

```text
serve --stdio
→ 创建/复用 session
→ 执行简单外部命令
→ 返回结构化结果
```

该切片不能包含 Shell 包装或临时字符串拼接。完成后再按管道、展开、控制流、
结构化原语和事务的顺序扩展。

## 结果

正向影响：

- 高频 AI 操作不使用脆弱的 Shell 字符串，同时保留执行任意二进制的通用能力。
- 原生消费者可以复用长期进程中的 cwd、环境变量和事务状态。
- Parser、Engine、OS Adapter 和传输适配器可以分别测试。
- Bash 兼容能力可以扩展，不会因早期做窄而推翻执行模型。

代价与风险：

- Parser 和兼容性测试工作量显著高于字符串转交 `bash -c`。
- 管道中的结构化值需要明确字节流适配规则。
- 长期 stdio 协议必须处理并发请求、取消、背压和会话隔离。

## 约束

- Oshell 不依赖模型 SDK，不实现 Agent 循环。
- 生产路径禁止调用 `sh`、`bash` 或等价 Shell。
- MCP、CLI 和 REPL 不得各自实现命令语义。
- 所有设计决策遵守 ADR-0002 的 AI-first 优先级。
- 任何扩大兼容范围的工作都必须更新能力矩阵和 conformance tests。
