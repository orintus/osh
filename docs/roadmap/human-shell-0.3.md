# Milestone: 0.3.0 — Fish-Class Human Shell

- 状态：`0.3.0-alpha.1`；Terminal profile 与 Human REPL 作业控制已实现
- 基线：`0.2.0-beta.1`
- 目标：Human REPL 可作为 fish 的日常替代，但不兼容 fish 配置或脚本

## Product Definition

`0.3.0` is complete when a macOS or Linux developer can use the Osh REPL for
normal daily terminal work without needing fish. The AI-first JSON, stdio and
MCP surfaces remain independent and keep their captured execution semantics.

Fish is the UX benchmark. Osh keeps one native language and does not load
fish, Zsh or Bash startup files or plugin formats.

## Workstream 1: Terminal Execution Foundation

- Introduce HumanTerminal as defined by ADR-0007.
- Run standalone external commands with terminal-native stdin/stdout/stderr.
- Stream external-only pipelines through terminal stdin/stdout/stderr.
- Stream output while commands run.
- Add foreground process groups, Ctrl-C, Ctrl-Z, resize and terminal
  restoration.
- Implement `jobs`, `fg`, `bg`, `disown` and `wait` for foreground/background
  job control.
- Do not apply the ordinary captured-command timeout to foreground interactive
  jobs.
- Remove command-specific PTY allowlists, including the interim `ls` special
  case.

Implemented in the current development slice:

- `&` applies to a complete AND-OR list and is represented in Execution IR.
- Human REPL background jobs, `jobs`, `wait`, `disown` and `kill %N`.
- `kill %N` accepts only Osh-owned process groups; `-9` selects SIGKILL.
- Background jobs use the shared Engine and isolated cloned Session state.
- One terminal pipeline uses one Osh-owned process group.
- Ctrl-Z stops the foreground group; `fg`, `bg` and SIGCONT restore or keep it
  running with the correct terminal ownership.
- Background terminal reads follow SIGTTIN and can be foregrounded.
- Shell exit cleans tracked process groups without descendants.
- `osh FILE.osh` executes scripts with the same background-job and signal
  commands.
- `kill` accepts HUP, INT, QUIT, KILL, TERM, STOP and CONT by name or number.
- Disowned jobs survive shell-process exit through OS process reparenting.

Still open in this workstream:

- Script positional parameters and multiline control-form editing.
- Reattaching a detached job from a later Osh process.
- Signals outside the documented job-control set.

### Current validation

The Human REPL job-control slice passed the complete
`scripts/acceptance.sh` gate on both targets:

- macOS arm64: ten rounds, fd `9 -> 9`, RSS approximately `6.08-6.50 MiB`,
  release binary 3.39 MiB.
- Linux arm64 Debian 13.7 via Lima `build-dev`: ten rounds, fd `9 -> 9`,
  RSS approximately `5.69-6.16 MiB`, release binary 3.88 MiB.

The gate included workspace tests, Clippy, release-size checks, six acceptance
scenarios per round and the 100-command resource stress. The PTY scenario
covered Ctrl-Z, `fg`, `bg`, SIGCONT, SIGTTIN, a foregrounded terminal pipeline,
tracked-job cleanup, and a disowned job continuing after shell exit before the
platform supervisor reaps it. Script tests cover background jobs, `jobs`,
`wait`, STOP/CONT, comments and task-file execution. Interactive config tests
cover default/explicit startup paths, PATH updates, aliases, abbreviations,
recursive source and prompt overrides.
Platform-default tests cover minimal inherited PATH, user-local tool
directories and duplicate prevention.

## Workstream 2: Daily Shell Language

- Functions.
- Persistent variables, exported environment, aliases and abbreviations.
- `source` and an Osh-native startup file. `~/.oshrc` is loaded by default, with
  `OSH_CONFIG`, `--config PATH` and `--no-config` overrides.
- Arithmetic, test expressions and richer conditionals.
- `case`/`switch`-class dispatch and `until`.
- Subshells and command grouping.
- Multiple command substitutions and nested quoting.
- Redirections and fd behavior required by daily pipelines.
- Script execution with the same Osh language semantics.

Implemented in the current development slice:

- Interactive `~/.oshrc` loading with non-fatal per-line errors.
- Built-in macOS/Linux PATH defaults that preserve and deduplicate inherited
  entries; `.oshrc` remains the user override layer.
- `export`, recursive `source`, aliases and abbreviations.
- Alias-aware highlighting and completion.
- Prompt templates with `{cwd}`, `{branch}`, `{exit}`, `{user}` and `{host}`.
- Existing persistent history and cross-terminal Rustyline editing remain the
  native history/completion/highlighting surface.

Still open:

- Functions and richer parameter expansion.
- Zsh/fish startup-file compatibility and plugin ecosystems.

## Workstream 3: Fish-Class Interaction

- History persistence and interactive search.
- Deterministic command, path, option and environment completion.
- Command-not-found suggestions.
- Multiline editing and portable syntax highlighting.
- Prompt configuration without requiring a plugin framework.
- Vi-edit mode or equivalent keyboard-mode configuration.
- Correct bracket paste, clipboard-friendly editing and terminal resize.

Implemented in the current development slice:

- Persistent history with latest-prefix dim inline hints.
- Tab and Right acceptance of the suggested history suffix; Tab falls back to
  ordinary completion when no hint is present.
- Deterministic Tab completion for builtins, aliases, executables, paths and
  environment names.
- Semantic syntax highlighting and configurable colored prompts.

Still open:

- Command-not-found suggestions.
- Vi editing mode and advanced multiline completion UX.

## Workstream 4: Compatibility and Reliability

- Pipelines that combine native operations, external commands and terminal
  output.
- Redirected and captured execution remain ANSI-free on machine surfaces.
- Process groups, jobs, PTYs, file descriptors and terminal modes are cleaned
  after cancellation, suspension, disconnect and shell exit.
- Managed mode applies its policy boundary consistently in HumanTerminal and
  Captured profiles.
- Release binary remains within the documented size budget.

## Acceptance Gate

The milestone is not complete until all of these are repeatable on macOS arm64
and Linux arm64:

- `vim`/`nvim`, `less`, `ssh`, `top`/`htop`, Python/Node REPLs and package
  managers start without a `tty` prefix.
- `npm`, `pnpm`, `yarn`, `git`, `cargo` and test runners stream output and can
  receive confirmations.
- Ctrl-C interrupts the foreground job; Ctrl-Z suspends it; `jobs`, `fg`, `bg`
  and `wait` behave predictably.
- Interactive jobs are not killed by the captured-command timeout.
- Pipelines and redirections preserve shell stdin/stdout/stderr semantics.
- Functions, aliases, variables, source files and startup configuration survive
  across REPL commands as specified.
- History, search, completion, hints and multiline editing pass PTY tests.
- JSON, stdio and MCP remain ANSI-free and semantically unchanged.
- No orphaned process groups, PTYs, jobs or terminal raw-mode state remain.
- Unix and Linux release artifacts stay at or below 10 MiB.

## Explicit Non-Goals

- Loading `.zshrc`, `.bashrc`, fish configuration or plugin ecosystems.
- Executing Bash, Zsh or fish scripts through another shell.
- Full bug-for-bug compatibility with fish syntax.
- IDE, language-server, project-wide semantic completion or editor panes.
- Windows support.

## Delivery Order

1. Execution profiles and terminal job controller.
2. Interactive external programs, signals and job control.
3. Daily language essentials and session state.
4. Fish-class editing, completion and prompt UX.
5. Cross-platform conformance, size gate and release freeze.
