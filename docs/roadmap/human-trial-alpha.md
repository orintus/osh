# Milestone: 0.2.0-alpha.1 — Human Trial Alpha

- 状态：`0.2.0-alpha.1` 已冻结（2026-12-05），并完成一轮真人试用，全部验收通过
- 目标平台：macOS 真人试用；Linux 必须通过同一套构建与测试

冻结内容包括版本号、结构化协议 v1、CLI/stdio 行为、Alpha.1 能力矩阵和本
路线图证据。后续行为变更进入 `0.2.0-alpha.2` 或更高版本，不在同一版本下
静默改变语义。

## 1. 试用目标

这是**受控的真人 Alpha**，不是完整的日常 Shell GA，也不是完整 Bash 兼容。

试用者应能按照简短指南安装并启动 Osh，完成真实的代码阅读、搜索、修改、
测试执行和交互式终端任务。除明确列出的不支持项外，不应被迫退回 Bash 才能
完成验收场景。

## 2. 必须达到的能力

### 安装与可诊断性

- 提供可重复的本地安装方式，不要求试用者理解 Cargo workspace。
- `osh --version` 返回版本、target、profile 和 commit。
- `osh doctor` 检查 config、policy、PATH、PTY、临时目录和关键依赖。
- 首次启动直接进入提示符；“Alpha 状态、security profile 和限制”通过
  `osh --version`、`osh doctor` 和已知限制文档查询。
- 所有致命错误包含稳定 error code 和不泄露秘密的修复 hint。

### 交互式 Shell

- 直接运行 `osh` 进入 REPL。
- Prompt 展示当前 cwd；Session 持久保存 cwd/env。
- 支持会话内历史、Ctrl-C 取消、Ctrl-D 退出和多行输入。
- 显式 PTY 模式可运行 `vim`、`less` 和密码提示。
- PTY、REPL 与 one-shot 共享同一 parser、Engine、policy 和 result contract。
- 命令完成后不遗留前台进程组、孤儿进程或占用中的 PTY fd。

### Bash 工作能力

真人试用前必须支持：

- 单双引号、反斜杠和空参数。
- 环境变量、`export`、`unset`、`$VAR` 和 `${VAR:-default}`。
- glob 和无匹配策略。
- 命令替换。
- `;`、`&&`、`||`、管道、`<`、`>`、`>>`、`2>`、`2>>`、`2>&1`。
- 字面 heredoc。
- `if`、`for`、`while`。
- 退出状态、信号映射、超时和取消。

函数、数组、别名、作业控制和 Bash 启动脚本不属于本里程碑。

### 结构化原语与事务

- `fs.read`、`code.search`、`fs.patch` 通过结构化协议稳定可用。
- `cd`、`pwd`、`export`、`unset` 持久改变 Session。
- `tx.begin`、`tx.commit`、`tx.rollback` 可恢复所有纳入事务的原生写入。
- 不支持的副作用必须在结果中明确标记为不可回滚。

### 安全与受控试用

- `local` 模式保持当前用户权限。
- `managed` 模式要求显式 workspace root 和 capability。
- 所有 Primitive、cwd 和重定向路径经过 managed 边界检查。
- 文件写入使用原子替换；失败关闭不产生半写文件。
- 文档明确：当前 `ExecuteCommand` 是协作式授权，不是 OS 沙箱。
- 试用期间不得要求用户关闭系统安全机制或暴露凭据。

## 3. 真人验收场景

每个场景都必须从干净 install 开始完整执行，并能通过结构化结果和人工观察验证。

1. **代码定位**：搜索符号，查看上下文，打开结果文件。
2. **安全修改**：`fs.patch` 修复两处代码；制造一次失败后用 `tx.rollback` 恢复。
3. **测试执行**：运行项目测试，截断长日志，按需读取完整结果。
4. **复杂管道**：组合 Primitive、外部命令、`2>&1`、`&&/||` 和 heredoc。
5. **交互终端**：用 PTY 运行分页器和编辑器，退出后 Session 和进程均正常。
6. **失败恢复**：缺失命令、超时、取消、权限拒绝、路径逃逸和 ambiguous patch
   均产生可理解错误，服务不崩溃、不挂起。

试用者还应完成至少 3 个未预先编写的编码任务。

## 4. 质量门禁

- `cargo test --workspace` 全部通过。
- `cargo clippy --workspace --all-targets -- -D warnings` 通过。
- `cargo fmt --all -- --check` 通过。
- macOS release build 成功；Linux 构建和测试通过。
- 上述 6 个验收场景连续执行 10 次无失败。
- 100 次连续命令后无子进程、PTY 或内存持续增长迹象。
- 无已知 P0 或 P1 缺陷。
- 真人试用指南、已知限制、故障恢复说明和示例命令齐全。

## 5. 明确排除

- Windows。
- 完整 POSIX/Bash 脚本兼容。
- Bash/Zsh 启动脚本、插件和别名生态。
- 函数、数组、关联数组和通用 fd 复制。
- 后台作业控制、`fg`、`bg`、`job`。
- 进程替换、brace expansion 和高级参数展开。
- OS 级强制文件系统和网络沙箱。
- MCP、桌面 UI 和签名自动更新。
- 外部命令副作用的自动事务回滚。

遇到排除项必须返回结构化 unsupported error，不能静默降级为 Bash。

## 6. 交付物

- `osh` release binary 和本地安装脚本。
- `osh doctor`。
- 真人试用指南。
- 已知限制清单和反馈模板。
- 版本化协议文档和示例。
- 本轮新增能力对应的 Bash capability matrix 更新。

## 7. 下一次真人试用的条件

Alpha.1 已完成真人试用。`0.2.0-alpha.2` 必须定义自己的退出条件，并继续以
真实试用反馈决定优先补函数、作业控制、MCP、OS 沙箱或更多 Bash 兼容，而不是
预先猜测。

## 8. 验收证据

- 冻结标签：`v0.2.0-alpha.1`。
- 常规 workspace 测试：70 passed；7 个 Alpha 端到端测试仅在
  `scripts/acceptance.sh` 中显式运行，避免普通单元测试重复启动安装和压力场景。
- macOS arm64（2026-12-05）：`scripts/acceptance.sh` 通过质量门禁、10 次
  干净安装、6 个验收场景 × 10 轮和每轮 100 次混合命令资源检查。
- 资源检查通过：连续 100 次混合请求后无子进程残留，文件描述符保持稳定；
  本机 10 轮 RSS 在短驻会话内部稳定，无持续增长。
- PTY 验收覆盖 REPL Ctrl-C 取消、取消后会话恢复、分页器正常退出及 PTY
  进程组无残留。
- Linux arm64 Debian 13.7（Lima `build-dev`，2026-12-04）：使用同一
  `scripts/acceptance.sh` 通过 Rustfmt、Clippy、workspace tests、release
  build、10 次干净安装、6 个验收场景 × 10 轮和每轮 100 次混合命令资源检查。
- Linux 资源检查通过：文件描述符每轮保持 `9 → 9`，短驻会话 RSS 约稳定在
  5.5 MiB，无子进程残留。验证过程中发现并修复了 Linux PTY 结束后因父进程
  持有 slave fd 而挂起的问题；REPL 与 `--tty` 测试已恢复为常驻测试。
- `osh` REPL 启动时不再输出状态横幅，直接进入提示符。
- `doctor` 检查 config、policy、PATH、临时目录写入、PTY，以及 `cargo`、
  `git`、`less` 依赖；必需检查失败时返回退出码 1 和稳定 `doctor_failed`
  错误。
- CLI 参数错误和应用启动错误均返回稳定 code/hint；`--json` 模式输出统一的
  `{"error":{"code","message","hint"}}` 对象。执行与原语错误在未提供专用提示
  时也有稳定的默认修复 hint。
- 真人试用（2026-12-04）：已完成一轮完整试用，全部验收场景通过，未发现阻塞
  继续试用或修复的 P0/P1 问题。
