# ADR-0007: Human Shell Execution Profiles

- 状态：已接受
- 日期：2026-12-05

## 背景

The Human TTY Layer in ADR-0006 is a presentation layer over captured
`ExecutionResult` values. That is sufficient for a preview, but not for the
`0.3.0` goal of replacing fish for daily interactive use.

Daily shell use requires terminal-native execution for arbitrary external
programs. Editors, pagers, SSH, package managers, REPLs and long-running build
tools may require a terminal, stream output, prompt for input, or create jobs.
Selecting behavior by command name such as `ls` creates an unbounded allowlist
and is not an acceptable architecture.

## Decision

Osh has two first-class execution profiles:

### Captured

Used by `-c`, JSON, protocol stdio and MCP:

- Pipe-based stdio with explicit input.
- Bounded output capture and artifacts.
- Stable timeout, cancellation and `interactive_required` behavior.
- No implicit terminal inheritance.
- One structured semantic contract across transports.

### HumanTerminal

Used by the Human REPL:

- A standalone external command follows normal terminal-shell behavior.
- External commands default to a terminal-native execution path rather than
  captured output.
- stdin, stdout and stderr connect to the terminal unless redirected.
- Output streams while the command runs.
- Ctrl-C, Ctrl-Z, window resize, signals and terminal restoration are owned by
  a shared terminal job controller.
- A foreground interactive command does not inherit the ordinary captured
  request timeout.
- Builtins and structured primitives remain native Osh operations.

The frontend selects the execution profile. Command names do not select it.
The interim automatic PTY behavior for standalone `ls` is a preview-only
special case and must be removed when HumanTerminal is implemented.

## Pipeline Direction

Human pipelines use one execution plan rather than per-command TTY guesses:

- earlier stages normally use pipes;
- the first stage may inherit terminal stdin when it is not redirected;
- the final stage may write to the terminal;
- stderr routing follows the redirect plan;
- foreground process groups and signal delivery follow shell semantics.

An operation that requires terminal control but cannot receive it fails
explicitly; it must not silently hang until timeout.

## State Ownership

- The Human shell session owns interactive state such as jobs, functions,
  aliases, abbreviations and shell options.
- The shared session kernel remains authoritative for cwd, environment and
  process ownership exposed to structured callers.
- State bridges must make mutations explicit. Human and machine paths must not
  maintain competing, silently diverging cwd or environment state.

## Compatibility Boundary

Fish is the interaction-quality benchmark, not a compatibility target.

Osh does not aim to load or execute:

- `.zshrc`, `.bashrc` or fish configuration;
- oh-my-zsh, fisher or other plugin ecosystems;
- ZLE or fish-specific widget/configuration formats;
- Bash, Zsh or fish scripts solely because they use those languages.

Osh keeps its own language and configuration model while targeting complete
daily interactive workflows.

Interactive shells load `~/.oshrc` by default. `OSH_CONFIG` or `--config`
selects an explicit file and `--no-config` disables startup loading. Non-
interactive `-c` and script execution do not load the interactive startup file.

The implemented startup subset supports `export`, PATH changes, recursive
`source`, `alias`, `abbr` and a `prompt` template. Aliases and abbreviations
expand at command positions; abbreviations apply only to interactive input.
Configuration failures are reported per line and do not prevent the REPL from
starting. This is an Osh-native configuration language, not a zsh/fish script
compatibility layer.

Before user configuration is loaded, Osh initializes an effective PATH from the
inherited process environment plus existing platform defaults. macOS reads
`/etc/paths` and `/etc/paths.d`; both platforms add standard local, Homebrew and
Rust tool directories when present. Osh does not execute `/etc/profile.d`,
`.zprofile` or other shell initialization code.

## Consequences

- Human and machine execution intentionally have different I/O and timeout
  policies while sharing correctness, policy, process ownership and cleanup.
- Human REPL output is not automatically an artifact. Captured structured
  execution remains available through the machine profiles.
- Job control and terminal ownership become core runtime concerns, not CLI
  presentation details.
- The `0.3.0` milestone can add shell features without weakening the AI-first
  structured contract.
