# Osh

Osh is an AI-native shell engine for agents, automation, and human
debugging. It combines schema-bound structured operations with a Rust-native
POSIX frontend, lowering both into one execution engine without invoking
`sh` or `bash` at runtime.

> **Status: early alpha (`0.3.0-alpha.1`, 2026-12-05).** Osh is not yet a
> complete Bash or fish replacement or production-ready operating-system
> sandbox. This baseline includes the Osh rename, protocol v2, MCP stdio and the
> first terminal-native execution profile.
> The first public release target is **`0.2.0-beta.1`**; see the
> [product scope](docs/product-scope.md). The next major product milestone is
> **`0.3.0`**, a Fish-class daily Human Shell.

## Why Osh

Traditional shells expose a text interface optimized for people, not language
models. Osh is designed to reduce quoting failures, context-heavy output,
interactive deadlocks, and loss of session state while retaining a familiar
non-interactive shell workflow.

Its design priorities are:

1. Correctness, determinism, and resource cleanup.
2. Efficient and reliable AI execution.
3. Complete daily Human REPL workflows.
4. Bash-compatible capability coverage.

## Architecture

Osh uses two frontends and one execution path:

```text
POSIX source  -> Rust lexer/parser/lowering --+
                                             +--> Execution IR -> Engine
Structured request -> schema validation -----+
                                                   |
                                     Runtime and native primitives
```

- External programs are resolved and spawned directly as executable plus argv.
- Structured requests do not pass through the POSIX parser.
- CLI, REPL, and stdio serving share the same session, policy, and result
  contracts.
- Structured results are authoritative; terminal output is a rendering layer.
- The planned `0.3.0` HumanTerminal profile executes external programs directly
  against the terminal while machine profiles retain captured execution.

See [the architecture overview](docs/architecture/dual-mode-shell-engine.md)
and [ADR-0001](docs/adr/0001-dual-mode-execution-engine.md) for details.

## Current capabilities

- Persistent sessions with `cwd`, environment, exit status, and output artifacts.
- Direct command execution, pipelines, redirection, heredocs, and basic
  `if`, `for`, and `while` control flow.
- Quoting, empty arguments, environment expansion, command substitution, and
  basic globbing.
- Structured `fs.read`, `fs.stat`, `fs.list`, `code.search`, `fs.patch` (exact
  edits or a single-file unified diff), `fs.write`, `fs.delete`, `fs.mkdir`,
  `fs.move`, `fs.copy`, output artifact reads, and explicit transaction rollback.
- Managed workspace boundaries and read/write/execute capabilities.
- Terminal-native execution for external commands and external-only pipelines
  in interactive sessions; Captured execution remains the default for machine
  interfaces.
- Protocol v2 stdio serving with explicit sessions, cancellation, bounded
  concurrency, and lifecycle events.
- Osh-owned process inspection and termination through opaque handles.
- MCP `2026-07-28` tools over stdio through `osh --mcp`.
- TTY-only shell syntax highlighting, deterministic completion, history-based
  inline hints, a quiet semantic prompt, and structured human result rendering
  that never alter JSON or captured bytes.
- Bounded stdout/stderr capture with truncation metadata and full artifacts.

The exact compatibility status is tracked in the
[Bash capability matrix](docs/compatibility/bash-capability-matrix.md).

The Fish-class Human Shell plan is tracked in
[`0.3.0` Human Shell](docs/roadmap/human-shell-0.3.md).

## Requirements

- macOS or Linux
- Rust `1.100.1` or a compatible pinned toolchain

The repository includes `rust-toolchain.toml`, so `rustup` can select the
required toolchain automatically.

## Quick start

Clone the repository:

```sh
git clone https://github.com/orintus/osh.git
cd osh
```

Build and inspect the binary:

```sh
cargo build -p osh-cli --bin osh
target/debug/osh --version
target/debug/osh doctor
```

`doctor` checks runtime configuration, the effective security policy, PATH,
temporary-directory writes, PTY support, and required `cargo`, `git`, and
`less` dependencies. It exits non-zero when a required check fails.

Run a one-shot command:

```sh
target/debug/osh -c 'printf "hello\n"'
```

Return the versioned structured result:

```sh
target/debug/osh --json -c 'printf "hello\n"'
```

Start the REPL:

```sh
target/debug/osh
```

The REPL starts directly at the prompt without a banner. Use `osh --version`
and `osh doctor` for build, policy, PATH and environment diagnostics.

## Interactive configuration

Interactive sessions load `~/.oshrc` by default:

```sh
export EDITOR=nvim

alias ll='ls -la'
abbr gco='git checkout'

prompt '{cwd} {branch} ❯ '
source "$HOME/.config/osh/work.osh"
```

`OSH_CONFIG` or `--config PATH` selects another file. `--no-config` disables
startup loading. Configuration is loaded only for the Human REPL, not for
`-c`, JSON, stdio, MCP or `.osh` script execution.

Osh initializes PATH itself. It preserves the inherited PATH, then adds
existing platform directories such as Homebrew, `/usr/local/bin`,
`~/.local/bin` and `~/.cargo/bin` without duplicates. Version-specific paths
such as a keg-only Node installation remain user configuration.

Custom prompt placeholders retain semantic color: `{cwd}` uses the directory
color and `{branch}` uses the Git-branch color. A non-zero `{exit}` is
highlighted as an error.

When editing at the end of a line, history entries beginning with the current
text appear as dim inline suggestions. Press Tab or Right to accept the
suggested suffix; when no history hint exists, Tab performs ordinary command
and path completion.

The Human REPL emits OSC 133 semantic prompt markers. Terminals that support
the protocol, including Ghostty, can distinguish an idle prompt from a running
command, preserve working-directory navigation and avoid unnecessary
close-confirmation prompts.

Aliases participate in command completion and highlighting. History remains
under `$XDG_STATE_HOME/osh/history`, fallbacking to
`~/.local/state/osh/history`. These surfaces are terminal-independent and do
not require Ghostty-specific integration.

Run an interactive terminal program:

```sh
target/debug/osh -c 'less README.md'
```

Start the MCP stdio server:

```sh
target/debug/osh --mcp
```

Install to `~/.local/bin`:

```sh
./scripts/install-local.sh
~/.local/bin/osh doctor
```

Osh does not edit shell startup files. Add `~/.local/bin` to `PATH` yourself
if it is not already present.

Fatal CLI errors have stable machine-readable codes and actionable hints. With
`--json`, the complete error is emitted as one JSON object:

```json
{
  "error": {
    "code": "managed_workspace_required",
    "message": "`--managed` requires `--workspace-root <PATH>`",
    "hint": "add `--workspace-root <PATH>` and explicit capability flags"
  }
}
```

## Structured requests

Protocol v2 requests can be sent to the long-lived stdio server. Create a
session before executing requests:

```sh
printf '%s\n' \
  '{"protocol_version":2,"type":"request","id":"create","method":"session.create","params":{}}' \
  | target/debug/osh serve --stdio
```

Protocol v1 clients receive `unsupported_protocol_version`; see the
[v2 protocol ADR](docs/adr/0004-protocol-v2.md).

Typed operations currently include:

- `fs_read`
- `fs_stat`
- `fs_list`
- `code_search`
- `fs_patch`
- `fs_write`
- `fs_delete`
- `fs_mkdir`
- `fs_move`
- `fs_copy`
- `output_read`
- `output_tail`
- `cd`, `pwd`, `export`, `unset`
- `tx.begin`, `tx.preview`, `tx.commit`, `tx.rollback`

## Security model

`local` mode retains the current user's operating-system permissions and is
intended for direct local use. `managed` mode requires an explicit workspace
root and capabilities:

```sh
target/debug/osh \
  --managed \
  --workspace-root . \
  --allow-read \
  --allow-exec \
  --json \
  -c 'pwd'
```

**The managed `ExecuteCommand` capability is a cooperative policy boundary,
not an OS sandbox.** An authorized external process keeps the caller's
operating-system permissions. Do not use Osh as root or for irreversible
system administration.

Native file writes use same-directory atomic replacement. Transactions
automatically cover transaction-aware native writes such as `fs.patch` and
creation/replacement through `fs.write`, and regular-file deletion through
`fs.delete`, single-level directory creation through `fs.mkdir`, and regular-file
movement and copying through `fs.move` and `fs.copy`;
arbitrary side effects from external programs are not automatically rollbackable.

## Current limitations

- Windows is not supported.
- Osh is not a complete POSIX or Bash implementation.
- Functions, arrays and Zsh/fish-compatible startup scripts are not supported.
- Osh-native `~/.oshrc` supports `export`, `source`, aliases,
  abbreviations and prompt templates; zsh plugin syntax is not compatible.
- Basic Human REPL background jobs support `&`, `jobs`, `wait`, `disown` and
  `kill %N`. Foreground transfer, Ctrl-Z, `fg`, `bg` and SIGCONT are supported.
  `osh FILE.osh` supports the same job table, configurable HUP/INT/QUIT/KILL/
  TERM/STOP/CONT signals, and disowned jobs survive shell exit through OS
  process reparenting.
- Deletion/move primitives, Streamable HTTP MCP, MCP resources/prompts/sampling,
  and stdout/stderr chunk streaming are not implemented.
- Generic file-descriptor duplication beyond `2>&1` is not supported.
- Heredocs are literal; variable expansion and `<<-` are not supported.
- MCP, a desktop UI, package signing, and automatic updates are outside this Alpha.
- Managed execution does not provide an operating-system filesystem or network
  sandbox.

Unsupported syntax returns an explicit structured error rather than silently
falling back to `sh` or `bash`.

## Development

Run the quality gates from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p osh-cli --bin osh
./scripts/check-size.sh
```

`cargo test --workspace` runs the unit, architecture, protocol-v2, MCP, and CLI
integration suites. The 7 human Alpha scenarios intentionally run only through
the acceptance gate below.

Run the complete re-playable Alpha acceptance gate:

```sh
./scripts/acceptance.sh
```

The gate builds a release binary, performs clean local installs, runs the six
acceptance scenarios ten times, and executes the 100-request mixed-command
resource check. Use `OSH_ACCEPTANCE_KEEP=1` to retain temporary install
artifacts. Run only the resource stress test with:

```sh
./scripts/stress.sh
```

The GitHub Actions workflow uses `workflow_dispatch` and is run manually to
avoid consuming limited macOS runner capacity during routine development.

## Documentation

- [Project context](PROJECT_CONTEXT.md)
- [Architecture](docs/architecture/dual-mode-shell-engine.md)
- [AI-first decision order](docs/adr/0002-ai-first-decision-order.md)
- [Roadmap](docs/roadmap/human-trial-alpha.md)
- [Session/Protocol/MCP roadmap](docs/roadmap/session-protocol-mcp.md)
- [First public Beta plan](docs/roadmap/public-beta.md)
- [Product scope](docs/product-scope.md)
- [Human TTY Layer ADR](docs/adr/0006-human-tty-layer.md)
- [Human TTY Layer plan](docs/roadmap/human-tty-layer.md)
- [Human Shell execution profiles ADR](docs/adr/0007-human-shell-execution-profiles.md)
- [0.3.0 Human Shell plan](docs/roadmap/human-shell-0.3.md)
- [Human trial guide](docs/trial/human-trial-guide.md)
- [Known limitations](docs/trial/known-limitations.md)
- [Bash compatibility](docs/compatibility/bash-capability-matrix.md)

## License

Osh is licensed under the [MIT License](LICENSE).
