# ADR-0002: AI-First 决策优先级

- 状态：已接受
- 日期：2026-12-04

## 背景

Osh 的定位是 AI-Native Shell。仅有“面向 AI”的描述不足以约束设计。
当人类可读性、传统 Shell 习惯或实现便利性发生冲突时，需要明确的决策
顺序，否则结构化能力会退化为字符串命令的另一层包装。

## 决策

Osh 的功能与接口发生冲突时，按以下顺序决策：

1. **正确性与确定性**：结果可验证，错误可分类，资源可回收。
2. **AI 执行效率**：更高首次成功率、更少往返、更少上下文消耗、更低延迟。
3. **任务能力覆盖**：逐步达到或超过 Bash 的非交互工作能力。
4. **人类可读性**：REPL、帮助文本和调试语法可以优化，但不得反向约束内核。

AI 执行效率不只等于 token 数量。以下因素按整体成本考虑：

- 模型首次生成合法请求的概率
- schema 校验与自纠错所需往返次数
- 输入和输出占用上下文的 token 数
- 无关输出、ANSI、进度条和重复日志造成的注意力干扰
- 工具长驻、进程启动和会话恢复的延迟
- 失败后能否获得稳定、机器可读的修复提示

## 具体规则

### 1. 不要求 AI 编写自定义文本 DSL

结构化操作由强类型请求直接表达，并直接进入 Execution IR。JSON、函数调用
参数或等价的 schema-bound 请求优先于另造一套文本语法。

文本语法只用于 POSIX 兼容入口和可选的人类 REPL 调试。结构化请求不得先
序列化为文本，再经过自定义 parser。

### 2. 结构化结果优于人类展示

Engine 返回机器可读的稳定对象。人类友好的颜色、表格和摘要由渲染层生成。
不能因为终端展示方便而改变权威结果结构。

### 3. 上下文预算是一等资源

原语必须支持输出上限、行/字节截断、head/tail 策略和结构化摘要。默认输出
应保留高信号信息，而不是完整回放人类终端。

### 4. 错误用于自纠错

失败结果应尽可能包含稳定错误类别、出错操作和 input span、安全重试说明、
可执行建议，以及不泄露敏感数据的诊断。

### 5. 新语法必须证明价值

新增自定义语法、缩写或编码前，需要说明它相对 schema-bound 请求降低了
失败率或上下文成本。无法证明时使用已有标准协议。

## 验证

AI-first 至少通过以下指标验证：

- 合法请求首次成功率
- 平均自纠错往返次数
- 代表性任务输入/输出 token 数
- 截断后高信号信息保留率
- 工具调用端到端延迟
- 同一请求在不同传输入口上的语义一致性

基准 fixture 和阈值在首个结构化原语实现时建立。

## 约束

- 任何新入口必须优先支持结构化请求。
- 人类可读性不得成为结构化协议字段臃肿或不稳定的理由。
- CLI、REPL 和 MCP 不得产生不同执行语义。
- 所有架构决策同时遵守 ADR-0001 的执行边界。

## 2026-12-05 修订

ADR-0007 makes the Human REPL a first-class Fish-class interactive shell in
`0.3.0`. The AI-first order above continues to govern the Captured profile used
by structured requests, JSON, stdio and MCP.

The HumanTerminal profile may use terminal-native process execution, streaming
output, job control and interactive timeout semantics. These differences must
not change authoritative structured results or cause the machine profile to
inherit terminal behavior.

“CLI, REPL and MCP have one semantic engine” continues to mean one command
language and one execution model, not one I/O policy for every frontend.
