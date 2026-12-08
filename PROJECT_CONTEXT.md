# `osh` — Project Context & Architecture Blueprint

## 1. Project Vision & Positioning
**`osh`** is an **AI-Native Universal Shell Engine** written in Rust.

* **What it is NOT**: It is not a Bash/Zsh wrapper (`sh -c ...`), nor is it tied to any specific coding agent (like Codex CLI or Claude Code).
* **What it IS**: It is a standalone, cross-platform (macOS/Linux) foundational execution runtime positioned directly between **Large Language Models (LLMs)** and the **Operating System Kernel**. Its Captured profile is the standard tool-use layer for AI agents; from `0.3.0`, its HumanTerminal profile also targets Fish-class daily human shell use.

The first production platform scope is macOS and Linux. Windows is deliberately
deferred, but platform-specific process, PTY, executable, path, permission, and
terminal behavior must stay behind adapter traits so Windows can be added with
Job Objects, ConPTY, and a Windows executable resolver without changing the
language or Engine semantics.

Osh is an execution engine, not an Agent Harness. Model selection, planning,
tool-loop control, and agent artifacts belong to upstream systems. The stdio
protocol is a first-class product surface for native long-lived consumers.

### Why `osh` Exists (Solving Bash's AI Pain Points)
1. **Token Bloat & Visual Noise**: Traditional shells emit ANSI color codes, progress bars, and ASCII formatting meant for human eyes, wasting LLM context windows.
2. **Quoting & Escaping Hell**: LLMs frequently fail on nested quotes, backslashes, and regex escaping when using `sed`, `awk`, or `echo` to edit files.
3. **Interactive Deadlocks**: Commands awaiting `stdin` (e.g., `vim`, `less`, missing `-y` flags, password prompts) hang stateless agent subprocesses indefinitely.
4. **Stateless Execution**: Subshells lose `cd` working directories and environment variables across tool calls.
5. **No Transaction Safety**: Destructive commands (`rm -rf`, bad overwrites) lack built-in atomic snapshots or rollback primitives.

---

## 2. AI-First Decision Priority

AI execution efficiency is the primary interface constraint for the Captured
profile. When machine-profile goals conflict, use this order:

1. Correctness, determinism, and resource cleanup.
2. AI execution efficiency: first-pass validity, fewer round trips, lower
   context use, lower latency, and actionable recovery.
3. Capability coverage relative to non-interactive Bash.
4. Human readability of machine results.

The `0.3.0` HumanTerminal profile is a separate first-class product surface.
Within that profile, prioritize terminal correctness and daily workflow
completeness before syntax breadth. Its rules are defined in
[ADR-0007](docs/adr/0007-human-shell-execution-profiles.md).

AI efficiency is not only token count. It includes request validity, schema
self-correction, irrelevant output, retries, and end-to-end latency. Human
rendering may be optimized, but must not shape or destabilize the authoritative
machine contract.

The accepted rules are defined in
[ADR-0002](docs/adr/0002-ai-first-decision-order.md). In particular:

- Structured operations use schema-bound requests and enter the Execution IR
  directly. AI is not required to write a custom text DSL.
- Structured results are authoritative; terminal tables and colors are views.
- Output budgets, truncation, stable errors, and self-correction hints are core
  features, not formatting details.
- Oversized structured output keeps head, tail, and truncation statistics while
  the full stream is available through a bounded session artifact handle.
- A new grammar or abbreviation must demonstrate lower failure or context cost
  before it is added.

---

## 3. Core Execution Strategy: Dual Modes, One Engine

The accepted architecture is defined in
[ADR-0001](docs/adr/0001-dual-mode-execution-engine.md) and
[dual-mode-shell-engine.md](docs/architecture/dual-mode-shell-engine.md).

Osh provides two input modes that lower into one versioned command IR. From
`0.3.0`, the same command semantics may be executed through Captured or
HumanTerminal I/O profiles; these profiles do not create separate command
languages or executors.

### Mode 1: AI-Native Structured Operations

High-frequency deterministic operations use schema-bound typed requests
implemented in Rust. These requests bypass text parsing and directly construct
the Execution IR:

- Native multi-line string fields for code and file mutation.
- Schema validation before execution.
- Native structured values and machine-readable errors.
- Core primitives:
  - `fs.read`: line-numbered, token-budgeted file reading with smart truncation.
  - `fs.patch`: exact replacement edits or single-file unified diff application
    with actionable mismatch diagnostics.
  - `fs.write`: guarded new-file creation and atomic full-file replacement.
  - `fs.delete`: guarded regular-file deletion with transaction snapshots.
  - `fs.mkdir`: single-level directory creation with transaction rollback.
  - `fs.move`: guarded regular-file movement with optional replacement.
  - `fs.copy`: atomic regular-file copying with optional replacement.
  - `fs.stat`: structured file or directory metadata.
  - `fs.list`: deterministic, bounded directory listing.
  - `code.search`: `.gitignore`-aware structured codebase search.
  - `output.read` / `output.tail`: bounded reads from full output artifacts.
  - `tx.begin` / `tx.commit` / `tx.rollback`: scoped native-write snapshots and
    recovery.
- `cd` / `pwd` / `export` / `unset`: native session state management.

Deletion/move primitives remain outside Alpha.4.

### Mode 2: POSIX Compatibility Layer

The POSIX frontend is parsed in Rust and lowers to the same IR as structured
operations. It does not invoke `bash`, `sh`, or another shell. Compatibility is defined by
non-interactive working capability and a conformance suite, with Bash used only
as a test oracle.

The IR must preserve room for arguments and quoting, expansion, pipelines,
redirection, conditionals, loops, functions, signals, and process groups.
Capabilities may be delivered incrementally, but unsupported syntax must return
a structured error.

### Mixed Execution

Structured primitives and external binaries can appear in the same program,
pipeline, and session. They share session, cwd, environment, policy, timeouts,
process cleanup, sanitization, and result contracts. Primitive output separates
machine `data`, human `stdout`, and raw pipeline `bytes`; external stages consume
the explicit byte channel rather than receiving serialized JSON or decorated
terminal text.

### Controlled External Binary Execution

External commands are resolved to an executable and argv, then spawned directly
through the OS process API. The engine provides an anti-hang watchdog, process
group cleanup, and bounded output while preserving the exit status and child
stdout/stderr in a structured result. ANSI/CR sanitization and interactive-input
preflight are future work; Alpha.4 relies on explicit PTY mode and timeouts.

Security has two selectable profiles backed by the same engine:

- `local`: direct local use defaults to the current user's OS permissions and
  Bash-like reach.
- `managed`: automation and restricted environments declare a workspace root
  and read/write/execute capabilities. Network policy, approvals, and strong OS
  sandboxing remain future platform work.

Profiles only alter policy and guard inputs. Missing authorization in a
non-interactive managed session fails closed and never upgrades implicitly.

Osh never loads `.bashrc`, `.profile`, `.zshrc`, or plugin startup files
implicitly. `local` inherits the caller environment; `managed` uses an explicit
allowlist plus schema-validated overrides.

The `0.3.0` interactive startup file is `~/.oshrc`. `OSH_CONFIG` or
`--config` overrides it and `--no-config` disables loading. Interactive startup
files are not loaded for `-c` or script execution. The supported subset includes
environment exports, recursive `source`, aliases, abbreviations and prompt
templates. Platform PATH defaults are native Rust behavior, not `.oshrc`
content: inherited entries are preserved and existing macOS/Linux tool
directories are appended without duplicates.

`0.2.0-beta.1` supports interactive programs through an explicitly requested
PTY. The `0.3.0` HumanTerminal profile replaces that stopgap: standalone
external commands in the Human REPL use terminal-native execution by default,
without command allowlists. Structured and automated requests remain in the
Captured profile with pipes, controlled stdin and bounded timeouts.

Transactions are explicit: only `tx.begin` creates a rollback boundary. Inside
an active transaction, transaction-aware native writes are journaled
automatically. External command side effects are not rollbackable in Alpha.4;
affected-path declarations are future work.

The Bash capability and verification scope is tracked in
[bash-capability-matrix.md](docs/compatibility/bash-capability-matrix.md).

### Alpha.4 baseline and 0.3.0 rename

`0.2.0-alpha.4` is the cumulative Session/Protocol/MCP milestone. The Alpha.1
baseline remains documented in
[human-trial-alpha.md](docs/roadmap/human-trial-alpha.md), while the current
delivery and evidence are tracked in
[session-protocol-mcp.md](docs/roadmap/session-protocol-mcp.md). The normative
supported/unsupported contract and first public version are defined in
[product-scope.md](docs/product-scope.md).

Implemented:

- Versioned protocol request/result v2 and a shared command IR.
- `osh-engine` session and execution lifecycle.
- Schema-bound structured requests using `{"mode":"structured","operation":...}`.
- `StageCommand` unifies external commands and session builtins in the same IR.
- `PrimitiveRunner` keeps Engine independent from filesystem/search implementations.
- `fs.read` with line ranges, output budgets, UTF-8 and binary-file checks.
- `code.search` with regex, `.gitignore`, glob filtering and bounded context.
- `fs.patch` with unique exact edits or single-file unified diffs, optional
  SHA-256 validation, permission preservation and same-directory atomic
  replacement.
- `fs.write` with create-only and optional SHA-256 guards, UTF-8/binary checks,
  permission preservation and same-directory atomic replacement.
- `fs.delete` for regular files; directory deletion remains outside this slice.
- `fs.mkdir` for one directory level; recursive creation and directory deletion
  remain explicit future work.
- `fs.move` for regular files inside the workspace; destination replacement is
  opt-in and directory movement remains future work.
- `fs.copy` for regular files inside the workspace; destination replacement is
  opt-in and directory copying remains future work.
- Persistent `cd`, `pwd`, `export`, and `unset` builtins shared by POSIX text and
  structured requests.
- Session-level `local`/`managed` policies with workspace paths and explicit
  read/write/execute capabilities.
- `;`, `&&`, and `||` with statement sequencing, short-circuiting, and exit
  status propagation.
- `2>&1` using shared OS pipes or shared output file handles.
- Literal `<<EOF` heredocs with pipeline support.
- Interactive REPL with history, multiline input, Ctrl-C/Ctrl-D, environment
  expansion, globbing, local command substitution and basic `if/for/while`.
- Standalone external commands use a direct terminal profile in interactive
  sessions; machine interfaces remain captured.
- `osh doctor` with config, policy, PATH, temporary-directory, PTY, and
  dependency checks; detailed build information and local installation.
- Explicit `tx.begin`/`tx.preview`/`tx.commit`/`tx.rollback`, with automatic snapshots for
  native `fs.patch`, `fs.write`, `fs.delete`, `fs.mkdir`, `fs.move` and `fs.copy` operations, including removal
  of files created inside a rolled-back transaction and restoration of deleted
  files.
- Full oversized stdout/stderr artifacts with `output.read` and `output.tail`.
- Basic `if`, `for`, and `while`, including loop iteration limits.
- Structured builtin results include a machine-readable `data` field.
- Stable CLI and execution error codes plus actionable hints.
- FIFO per-session execution queues with globally bounded cross-session
  concurrency.
- Opaque process handles with `process.list`, `process.inspect`, and
  `process.kill` scoped to Osh-owned process groups.
- Protocol v2 request, cancel, session-control, response, and lifecycle event
  frames.
- MCP `2026-07-28` stdio adapter backed by official `rmcp 3.12.1`.
- Presentation-only Human TTY Layer for REPL highlighting, deterministic
  completion, a quiet semantic prompt and structured result rendering.
- `osh serve --stdio` newline-delimited JSON with a persistent in-process
  session; malformed requests and command failures return errors without
  terminating the server.
- Rust-native parsing for supported simple and compound command forms with
  quotes and escapes.
- Multi-stage pipelines using direct OS pipes.
- Typed `mode:"pipeline"` requests for one read-only primitive followed by one
  or more external commands.
- `<`, `>`, `>>`, `2>`, and `2>>` file redirection relative to the session cwd.
- Direct external process spawn plus cwd and environment overrides.
- Timeout handling with cleanup of every process group in the pipeline.
- Bounded stdout/stderr capture with head/tail truncation statistics.
- `osh -c '<SOURCE>'` human output, `--json`, and exit-code propagation.
- Banner-free REPL startup; diagnostics remain available through
  `osh --version` and `osh doctor`.
- Cross-platform REPL and PTY tests, including Ctrl-C cancellation and process
  group cleanup.
- Architecture tests preventing reverse crate dependencies and production
  system-shell spawning.

Not implemented or explicitly excluded from Alpha.4:

- Desktop UI, Windows, MCP resources/prompts/sampling, and stdio MCP transports
  other than stdio.
- Deletion, move, and non-transaction native writes.
- Primitive file redirection, multiple primitive stages, `fs.patch` pipelines,
  and external-command-to-primitive streaming.
- Builtin execution inside pipelines or redirected builtin output.
- Arithmetic and `test` expressions, functions, arrays, `case`,
  `until`, subshells/grouping, script positional parameters and multiline
  control-form editing.
- Human REPL job control is implemented, including terminal foreground-group
  transfer, Ctrl-Z, `fg`, `bg`, SIGCONT and SIGTTIN behavior.
- `.osh` scripts use the same job table and configurable signal model.
- Disowned jobs survive shell-process exit through OS process reparenting;
  reattaching them from a later Osh process is not implemented.
- General fd duplication beyond `2>&1`, heredoc expansion, and `<<-`.
- ANSI/CR sanitization and `interactive_required` preflight.
- stdout/stderr chunk streaming; complete output remains in final results and
  artifacts.

---

## 4. Planned Repository Structure (Cargo Workspace)

The current checkout implements the `0.3.0-alpha.1` rename and first Terminal
profile slice. The tree below also
shows planned modules; target-only files are not evidence of implementation.

```text
osh/
├── Cargo.toml                  # Workspace root & shared dependency versions (Rust 2024 Edition)
├── PROJECT_CONTEXT.md          # Architectural reference & AI coding assistant context
├── docs/
│   ├── adr/                    # Accepted architecture decisions
│   ├── architecture/           # Cross-crate design documents
│   └── compatibility/          # Bash capability and conformance matrix
└── crates/
    ├── osh-protocol/        # [Contract Layer] Execution IR, requests, results, events, traits
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── ir.rs           # Versioned Program/Statement/Pipeline/Stage model
    │       ├── request.rs      # Source mode, timeout, cwd, policy and transport request
    │       ├── result.rs       # Structured result, stdout/stderr and stable errors
    │       ├── serve.rs        # Stdio request/response envelopes
    │       ├── event.rs        # Ordered execution and session events
    │       ├── policy.rs       # Capability, risk and approval contracts
    │       └── traits.rs       # OS-facing engine and runtime traits
    │
    ├── osh-parser/          # [Language Layer] Rust-native POSIX compatibility parser
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── lexer.rs        # Tokens, quoting and raw multi-line input
    │       ├── ast.rs          # Shared syntax AST
    │       ├── posix.rs        # POSIX-compatible grammar
    │       ├── expansion.rs    # Variable, glob and command expansion
    │       └── lower.rs        # AST to Execution IR
    │
    ├── osh-engine/          # [Kernel Layer] Resolution, scheduling, interpretation and sessions
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── engine.rs       # Request lifecycle and execution limits
    │       ├── resolver.rs     # Primitive and external command resolution
    │       ├── session.rs      # cwd, env, state, transactions and lifecycle
    │       ├── pipeline.rs     # Pipeline/redirect scheduling and stream adapters
    │       └── interpreter.rs  # Statements, status and control-flow semantics
    │
    ├── osh-primitives/      # [Native Layer] Typed AI-native operations
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── fs.rs           # fs.read
    │       ├── search.rs       # code.search
    │       ├── patch.rs        # fs.patch atomic replacement
    │       ├── process.rs      # Process inspection and management primitives
    │       └── transaction.rs  # Scoped snapshots and rollback
    │
    ├── osh-runtime/         # [OS Adapter Layer] Process, PTY, signals, sanitization and guards
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── process.rs      # Direct executable spawn and IO capture
    │       ├── pty.rs          # Explicit PTY sessions and terminal cleanup
    │       ├── environment.rs  # Environment inheritance and isolation
    │       ├── sanitizer.rs    # ANSI/CR cleanup and bounded head/tail output
    │       ├── guard.rs        # Path boundary and capability enforcement
    │       └── signal.rs       # Process-group and signal handling
    │
    ├── osh-mcp/             # [MCP Adapter] JSON-RPC tools mapped to the same engine
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── protocol.rs
    │       ├── tools.rs
    │       └── server.rs
    │
    └── osh-cli/             # [Composition Root] Single binary: run, serve, REPL and MCP
        ├── Cargo.toml
        └── src/
            ├── main.rs         # Process entry and stable exit mapping
            ├── lib.rs          # Testable CLI composition surface
            ├── app.rs          # Shared application wiring
            ├── run.rs          # One-shot execution
            ├── serve.rs        # Long-lived versioned stdio session for native consumers
            ├── repl.rs         # Human/debug terminal renderer
            ├── output.rs       # Human and JSON renderers
            └── error.rs        # CLI errors and exit-code contract
```

---

## 5. Tech Stack & Key Dependencies
* **Language**: Rust (Edition 2024)
* **Async Runtime**: `tokio` (full features)
* **OS Syscalls**: `nix` (Unix process groups and signals)
* **Parser**: Hand-written lexer/POSIX parser with no shell runtime dependency
* **CLI & Serialization**: `clap` (derive), `serde`, `serde_json`
* **Primitives**: `ignore`, `globset`, `regex`, `sha2`
* **Errors**: `thiserror`

---

## 6. Result and Transport Contract

Every command (primitive or external) resolves to a versioned structured
payload designed for minimal token consumption and maximum machine
self-correction. The authoritative result includes structured output, child
stdout/stderr, truncation state, session effects, errors and hints.

```json
{
  "protocol_version": 1,
  "ok": true,
  "exit_code": 0,
  "cwd": "/Users/dev/osh",
  "duration_ms": 42,
  "stdout": {
    "text": "hello",
    "bytes": 5,
    "truncated": false
  },
  "stderr": {
    "text": "",
    "bytes": 0,
    "truncated": false
  }
}
```
* **`hint` (Self-Healing Mechanism)**: Every failure receives an actionable
  hint, either specific to the operation or from a stable default mapping.

Exit semantics have two layers. `osh -c` preserves external command exit
codes `0–255` and maps signals to `128 + signal`. Structured results add stable
Osh error categories. Parser, policy, and timeout failures use distinct
Osh codes; a failed command never terminates a long-lived stdio server.

Transport rules:

- `osh -c '<SOURCE>'`: the primary one-shot text entry in a temporary
  session. It accepts POSIX-compatible text.
- Structured operations: schema-bound requests through a structured transport;
  they bypass the POSIX parser and directly construct the Execution IR.
- `osh`: interactive REPL using the same parser and engine.
- `osh serve --stdio`: protocol v2 newline-delimited JSON with explicit
  sessions, request cancellation, bounded cross-session concurrency, responses,
  and ordered lifecycle events. Protocol v1 clients receive
  `unsupported_protocol_version`.
- `osh --mcp`: MCP `2026-07-28` tools over stdio, backed by the same session
  manager and engine.
- Raw child output must never share the structured protocol stream.

---

## 7. Development Roadmap (Incremental Milestones)

The Session/Process, Protocol v2, and MCP sequence is implemented for
`0.2.0-alpha.4` and tracked in
[session-protocol-mcp.md](docs/roadmap/session-protocol-mcp.md).

The first public release is `0.2.0-beta.1`; its hardening-only plan is in
[public-beta.md](docs/roadmap/public-beta.md).

The next product milestone is `0.3.0`, a Fish-class Human Shell tracked in
[human-shell-0.3.md](docs/roadmap/human-shell-0.3.md). Its architecture is
defined by ADR-0007:

1. Add Captured and HumanTerminal execution profiles.
2. Implement terminal-native external commands, job control and signal handling.
3. Complete daily shell language and session configuration.
4. Add Fish-class history, completion, hints and editing UX.
5. Remove command-specific PTY patches after the general path is stable.

After `0.3.0`, add deletion/move primitives, stdin-aware primitives, declared
external side-effect transactions, OS-level sandboxing, and non-stdio MCP
transports according to demonstrated workflows and threat models.

---

## 8. Coding Guidelines for AI Assistants Working on `osh`
* **Zero Shell Wrapping**: Never use `Command::new("sh")` or `Command::new("bash")` in production runtime paths. Always resolve binaries directly or execute native Rust syscalls.
* **Platform Target**: Primary development and testing target is **macOS (Darwin)**, maintaining clean abstractions for Linux compatibility.
* **Error Handling**: Use `thiserror` for structured library and CLI-boundary errors. All runtime errors must translate cleanly into the JSON `Result Contract` rather than panicking.
* **One Semantic Engine**: CLI, stdio and MCP must not reimplement command
  semantics. Structured requests and POSIX text lower to the same Execution IR.
* **AI-First Gate**: Evaluate interface changes first on correctness, first-pass
  request validity, round trips, context cost and latency. Human readability is
  the lowest-priority tiebreaker.
* **No Custom Text Round Trip**: Structured requests must never be serialized
  into a custom DSL only to be parsed again.
* **Test the Boundaries**: Parser behavior, engine semantics and OS execution
  require separate tests. Architecture tests must reject reverse dependencies.
* **Document Capability Changes**: Update the Bash capability matrix whenever a
  compatibility item changes state.
