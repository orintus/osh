# ADR-0006: Human TTY Layer

- 状态：已接受
- 日期：2026-12-05

## 背景

Osh is AI-first, but a capable human REPL is important for discoverability,
demonstration, and daily use. Machine-readable results must remain independent
from terminal presentation.

## 决策

Osh adds a presentation-only Human TTY Layer. It may provide:

- Shell-syntax highlighting while editing REPL input.
- Deterministic local completion for commands, paths and environment names.
- History-prefix inline hints rendered as dim suffix text at the cursor end.
- Tab accepts an active hint before attempting ordinary completion.
- OSC 133 A/B/C/D markers identify prompt, input, command start and command
  completion without depending on a specific terminal emulator.
- A human rendering of `ExecutionResult` with grouped status, output, data,
  artifact and failure sections.

The Human TTY Layer must not:

- change Parser, Execution IR, Engine behavior or captured bytes;
- colorize arbitrary stdout/stderr produced by external commands;
- add ANSI sequences to JSON, artifacts, stdio protocol frames or MCP responses;
- parse external stdout as JSON or infer source-code language;
- use network services, language servers or model-generated completions;
- turn Osh into an editor or IDE.

## Activation

- Human rendering and completion are enabled only when stdin/stdout are TTYs.
- `NO_COLOR` or `TERM=dumb` disables ANSI styling.
- The default presentation is the Quiet Semantic style: ANSI 16 colors only,
  no icon-font requirement, a two-line Git prompt and a one-line non-Git
  prompt.
- `--json` remains the authoritative compact machine view and never gains ANSI.
- Protocol v2 stdio and MCP are unaffected.
- Managed sessions only complete paths inside their workspace and only suggest
  executable commands when execution is permitted.
- In the REPL, a standalone `ls` command uses PTY presentation and the
  platform `ls` color option so native columns, file types and colors are
  preserved. Pipelines, redirections, JSON and stdio remain non-PTY. This is an
  interim preview behavior and is superseded by ADR-0007.

## Completion Rules

- Completion is local and deterministic.
- Candidates include supported builtins, PATH executables, files, directories,
  and environment variable names.
- Environment variable values and secret-looking data are never displayed.
- PATH and directory candidates are cached and prefix-filtered.
- Tab completion is supported; no model-based inline suggestion is required.

## Rendering Rules

- The renderer consumes the structured `ExecutionResult`, not terminal text.
- `data` may be pretty-printed and syntax-styled in a TTY.
- Status uses `✓`/`✗`, section labels are dim, and machine output is never
  modified by these presentation choices.
- External command stdout/stderr remains text and is never reinterpreted.
- `ls` output is not parsed or recolored by Osh; the command renders its own
  terminal output.
- Truncation, artifact handles, failure code and hint must stay visible.
- Piped and redirected output retains the current non-ANSI behavior.
- The Git prompt reads `.git/HEAD` directly and does not run `git status`.
- No theme marketplace, configuration surface or Nerd Font dependency is
  introduced.

## Consequences

Human discoverability improves without changing the machine contract.
Highlighter and completer code stays inside `osh-cli`; protocol and engine
crates do not depend on terminal presentation libraries.
