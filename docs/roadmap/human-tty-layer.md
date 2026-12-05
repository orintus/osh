# Milestone: 0.2.0-beta.1 — Human TTY Layer

- 状态：Quiet Semantic 已实现并通过 macOS/Linux 验收
- 归属：首个公开 Beta 的人类交互范围
- 后续：Fish 级日常交互能力由
  [0.3.0 Human Shell](human-shell-0.3.md) 继续实现

## Default Visual Style: Quiet Semantic

- Use the ANSI 16-color palette only; no Nerd Font, Powerline glyphs or icon
  packages are required.
- In Git repositories, show a two-line prompt:
  `~/Orintus.ai/Osh  main` followed by `❯`.
- Outside Git, keep the prompt on one line: `~/Projects ❯`.
- Shorten long paths to the final directory component, for example
  `~/…/Osh`.
- Color the working directory cyan, branch magenta, nonzero status red, and
  the prompt marker green on success or red on failure.
- Do not run `git status` from the prompt; reading `.git/HEAD` is sufficient.
- Highlight known commands green and unknown commands yellow. Paths and
  variables are cyan and magenta; complete strings are green and unterminated
  strings are red. Connectors and redirections are yellow.
- Render structured results with `✓` or `✗`, dim section labels, semantically
  colored JSON and dim artifact metadata.
- A standalone `ls` in the REPL keeps the platform command's native columns,
  file-type colors and directory formatting by running it against a PTY. This
  is an interim behavior to be replaced by the general HumanTerminal profile.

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

- Add a `rustyline::Highlighter` implementation in `osh-cli`.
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
- Standalone interactive `ls` preserves native terminal columns and colors;
  pipelines and redirected `ls` remain byte-oriented.
- `--json`, protocol v2 stdio and MCP output remain byte-for-byte ANSI-free.
- Preserve existing exit codes and error text.
- No configuration UI, editor panes or language-server integration.

## Test Plan

- Unit tests for highlighter spans and incomplete syntax.
- Unit tests for Git and non-Git prompts, path shortening, exit status and
  ANSI-disabled output.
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
- The default prompt follows the Quiet Semantic style without requiring a
  font, theme or Git subprocess.
- Git and detached-worktree prompt extraction, long-path shortening and
  ANSI-disabled prompts have focused unit coverage.
- JSON, piped output, protocol v2 and MCP remain ANSI-free.
- macOS arm64 (2026-12-05): release 3.26 MiB; full acceptance passed 10 rounds
  with fd `9 -> 9`.
- Linux arm64 Debian 13.7 via Lima `build-dev` (2026-12-05): release 3.76 MiB;
  full acceptance passed 10 rounds with fd `9 -> 9`.
