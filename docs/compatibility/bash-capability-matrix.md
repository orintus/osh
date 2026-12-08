# Bash 非交互能力矩阵

本矩阵是 `0.3.0-alpha.1` 当前范围的能力状态源。Bash 是参考实现和测试基准，
不是生产运行时依赖。

公开发布支持和排除范围以
[Product Scope](../product-scope.md) 为规范来源；本矩阵只描述兼容状态。

冻结状态、验收记录和真人试用结果以
[Human Trial Alpha 路线图](../roadmap/human-trial-alpha.md) 为准。未实现的
语法必须返回结构化错误，不能静默交给系统 Shell。

## 状态定义

- `未开始`：没有实现或验收测试。
- `部分`：有实现，但兼容性、边界或跨平台验证仍不完整。
- `完成`：当前 Alpha 定义的核心语义、错误路径和端到端测试均通过。
- `超过`：在 Bash 文本接口之外提供稳定的结构化能力。

`完成` 只表示对应行的冻结范围，不代表完整 Bash 兼容。

## `0.3.0` Human Shell 目标

`0.3.0` 计划将 Human REPL 提升为可日常替代 fish 的完整交互 Shell，重点包括
HumanTerminal 外部程序执行、作业控制、函数/变量/别名、显式启动配置、
source 和 Fish-class 历史、补全、提示与多行编辑。

这不是 Bash、Zsh 或 fish 配置/插件兼容目标。本矩阵中的“未开始”和“部分”
仍是当前 `0.3.0-alpha.1` 的真实状态；`0.3.0` 范围和验收门禁以
[Human Shell 路线图](../roadmap/human-shell-0.3.md) 为准。

## 语言与展开

| 能力 | Bash 参考 | 当前状态 | 验收与差异 |
| --- | --- | --- | --- |
| 简单命令与 argv | 是 | 完成 | 直接 executable + argv 执行；支持顺序、短路和管道组合 |
| 单/双引号与反斜杠 | 是 | 部分 | 基础引号、空参数和简单转义已测试；高级转义未覆盖 |
| 参数展开 | 是 | 部分 | 支持 `$VAR`、`${VAR}`、`${VAR:-default}`、`$?`；不支持高级参数展开 |
| 命令替换 | 是 | 部分 | 本地模式 `$()` 已实现；managed 模式复用仍有限 |
| 算术和条件表达式 | 是 | 未开始 | 不支持 `$(( ))`、`test`、`[`、`[[` |
| glob 与隐藏文件规则 | 是 | 部分 | 基础 glob、排序和无匹配字面量已测试；隐藏文件规则未完整验证 |
| here-string | 是 | 未开始 | 不支持 `<<<` |
| 结构化文件与代码操作 | 否 | 超过 | `fs_read`、`fs_stat`、`fs_list`、`code_search`、`fs_patch`（精确替换或单文件 unified diff）、`fs_write`、`fs_delete`、`fs_mkdir`、`fs_move`、`fs_copy`、`output_read`、`output_tail` |

## 组合

| 能力 | Bash 参考 | 当前状态 | 验收与差异 |
| --- | --- | --- | --- |
| 顺序命令 `;` | 是 | 完成 | Session effect、退出状态和程序级 deadline 已实现 |
| `&&` / `||` | 是 | 完成 | 短路和状态传播已通过端到端测试 |
| 外部命令管道 | 是 | 部分 | 多阶段 OS 管道、stderr 汇聚和最后阶段状态已实现；无 `pipefail` |
| Primitive → 外部命令 | 否 | 部分 | 只读 Primitive 可作为首阶段；不支持多 Primitive 或反向流 |
| `<`、`>`、`>>` | 是 | 完成 | 相对 Session cwd 解析并进行 managed 路径检查 |
| `2>`、`2>>`、`2>&1` | 是 | 完成 | 文件和管道合并场景已测试 |
| 通用 fd 复制与重定向 | 是 | 未开始 | 除 `2>&1` 外不支持 |
| 字面 heredoc | 是 | 完成 | `<<EOF`、直接输入和管道首阶段已测试 |
| heredoc 展开与 `<<-` | 是 | 未开始 | Alpha.1 只接受字面正文 |

## 控制与复用

| 能力 | Bash 参考 | 当前状态 | 验收与差异 |
| --- | --- | --- | --- |
| `if` / `elif` / `else` | 是 | 完成 | 条件状态和分支执行已测试 |
| `case` | 是 | 未开始 | 不支持 |
| `for` | 是 | 完成 | 基础词列表迭代；有迭代上限 |
| `while` | 是 | 完成 | 基础条件循环；有迭代上限 |
| `until` | 是 | 未开始 | 不支持 |
| 函数与局部变量 | 是 | 未开始 | 不支持参数、返回状态和作用域 |
| 子 shell / 分组 | 是 | 未开始 | 不支持 Session 状态隔离 |
| 作业与后台进程 | 是 | 部分 | REPL 和 `.osh` 脚本支持 `&`、`jobs`、`fg`/`bg`（有终端时）、Ctrl-Z、`wait`、`disown` 和 `kill -SIGNAL %N`；disowned 作业跨 Shell 退出存活；跨进程重新接管未完成 |

## 会话与运行控制

| 能力 | Bash 参考 | 当前状态 | 验收与差异 |
| --- | --- | --- | --- |
| `cd` / `pwd` / `export` / `unset` | 是 | 完成 | 作为独立命令持久修改 Session |
| 管道或重定向中的 builtin | 是 | 未开始 | 明确返回 `unsupported_command_context` |
| 退出码 | 是 | 完成 | 保留 `0–255`，失败结果包含稳定错误类别 |
| 信号映射 | 是 | 部分 | 子进程信号映射为 `128 + signal`；完整信号矩阵未覆盖 |
| 超时与取消 | 部分交互 Shell 能力 | 完成 | timeout、REPL Ctrl-C、v2 request cancel、queued cancel 和进程组终止已测试 |
| 输出截断与 artifact | 否 | 完成 | head/tail、截断统计、完整 artifact 和 `output_read`/`output_tail` |
| ANSI/CR 净化 | 否 | 未开始 | 当前保留原始输出字节 |
| 终端 profile | 交互 Shell | 部分 | 独立外部命令直接继承终端并流式输出；作业控制和完整 TUI 信号矩阵尚未完成 |
| 原生文件事务 | 否 | 完成 | `tx.begin`/`tx.preview`/`tx.commit`/`tx.rollback` 自动覆盖 `fs.patch`、`fs.write`、`fs.delete`、`fs.mkdir`、`fs.move` 和 `fs.copy`；预览包含待提交路径和文本 diff |
| 外部命令副作用事务 | 否 | 未开始 | 不声明或不回滚外部程序副作用 |
| local/managed policy | Shell 原生权限 | 部分 | workspace 与 capability 边界已实现；审批和 OS 沙箱未实现 |
| 会话生命周期 | 否 | 完成 | 每 session FIFO、跨 session bounded concurrency、close/cancel 清理 |
| Osh-owned 进程控制 | Shell 部分能力 | 完成 | opaque handle 的 list/inspect/kill；不接受任意 PID |
| 结构化结果与自纠错 | 否 | 完成 | 协议 v2、稳定错误 code 和可执行 hint |
| stdio 生命周期事件 | 否 | 完成 | accepted/started/finished/cancelled、process 和 session 事件 |
| MCP 工具接口 | 否 | 超过 | `rmcp` stdio、专用强 schema tools，复用同一 Engine |

## Alpha.4 明确排除

- 函数、数组、关联数组、别名和启动脚本。
- 作业控制、后台进程和通用 fd 操作。
- 进程替换、brace expansion 和高级参数展开。
- 桌面 UI、Windows、MCP Streamable HTTP/resources/prompts/sampling 和签名自动更新。
- OS 级强制文件系统或网络沙箱。
- 外部命令副作用的自动事务回滚。

## 完成规则

能力进入 `完成` 前必须具备：

- 正常路径、失败路径、非法输入和资源清理测试。
- macOS 与 Linux 验证。
- CLI、stdio 或 PTY 能力需要端到端合同测试。
- 兼容差异必须记录；无法兼容时明确返回结构化错误。
