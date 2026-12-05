# Milestone: 0.2.0-beta.1 — Human TTY Layer

- 状态：已实现并通过 macOS/Linux 验收
- 归属：首个公开 Beta 的人类交互范围

## Goal

Improve REPL discoverability and result readability while preserving the
AI-first structured contract and the 10 MiB release limit.

## Workstream 1: Result Renderer

- Split result writing into authoritative JSON and presentation-only human
  rendering.
- Human rendering consumes `ExecutionResult`.
- Show status, exit code, duration, cwd, stdout, stderr, structured `data`,
  truncation and artifact handles.
- Always surface failure code and hint.
- Apply ANSI only when the destination is a TTY, `NO_COLOR` is unset and
  `TERM != dumb`.
- Never alter `stdout.text`, artifact bytes or the JSON result.

## Workstream 2: REPL Syntax Highlighting

- Add a `rustyline::Highlighter` implementation in `oshell-cli`.
- Distinguish commands, builtins, arguments, quotes, variables, connectors,
  pipes, redirections and incomplete syntax.
- Reuse parser/lexer knowledge where practical; highlighting must not affect
  execution semantics.
- Preserve multiline editing and cancellation behavior.

## Workstream 3: Deterministic Completion

- Add a `rustyline::Completer`.
- Complete supported builtins, PATH executables, files, directories and
  environment variable names.
- First word resolves command candidates; redirection positions prefer paths;
  `$` prefixes prefer environment names.
- Cache PATH and directory scans; prefix-filter before sorting and display.
- Managed completion must respect workspace root and command capability.
- No network, model call, shell invocation or secret-value expansion.

## Workstream 4: UX Constraints

- Human output remains plain text when piped or redirected.
- External command output is never syntax-highlighted or reparsed.
- `--json`, protocol v2 stdio and MCP output remain byte-for-byte ANSI-free.
- Preserve existing exit codes and error text.
- No configuration UI, editor panes or language-server integration.

## Test Plan

- Unit tests for highlighter spans and incomplete syntax.
- Unit tests for builtin, PATH, path and environment completion.
- PTY tests for ANSI-enabled and ANSI-disabled rendering.
- Pipe tests proving structured output remains ANSI-free.
- Golden tests for human renderer sections and failure hints.
- Regression tests proving JSON and MCP schemas do not change.
- Completion performance test with a large synthetic PATH.
- macOS and Linux acceptance plus the 9.5 MiB warning / 10 MiB failure gate.

## Exit Criteria

- REPL input has useful shell-syntax highlighting.
- Tab completion handles commands, normal paths and environment names.
- Human result rendering makes status, output, data and errors immediately
  legible.
- No ANSI appears in machine surfaces.
- No IDE/editor features or large syntax-highlighting dependency is introduced.
- Release binary remains below the size budget.

## Evidence

- Shell input syntax highlighting for commands, builtins, quotes, variables,
  connectors, pipes and redirections.
- Deterministic completion for builtins, PATH executables, files, directories
  and environment variable names.
- Managed completion filters paths outside the workspace and hides command
  completion without execute capability.
- Structured results render status, cwd, stdout/stderr, data, artifacts and
  failure hints in TTY sessions.
- JSON, piped output, protocol v2 and MCP remain ANSI-free.
- macOS release: 3.25 MiB; Linux release: 3.76 MiB.
- macOS and Linux acceptance: 10 rounds passed with fd `9 -> 9`.
