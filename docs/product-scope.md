# Oshell Product Scope

## Positioning

Oshell is an AI-native execution shell for agents and developers on macOS and
Linux. It combines schema-bound structured operations with a constrained
POSIX-compatible, non-interactive frontend over one Session Manager, Execution
IR, and Engine.

Oshell is not:

- a complete Bash, Zsh, or POSIX shell implementation;
- a wrapper around `bash -c` or `sh -c`;
- an Agent Harness, model runtime, planner, or task orchestrator;
- an operating-system sandbox in the current release;
- a Windows shell;
- a desktop terminal application.

## Release Versions

- Current internal milestone: `0.2.0-alpha.4`.
- **First public release: `0.2.0-beta.1`.**
- `0.2.0` is the first non-beta release only after all Beta gates pass.
- `1.0.0` is not the first public release. It requires stable public
  compatibility and security guarantees and has no implied date.

Alpha and Beta versions may add backward-compatible fields and tools. Protocol
v2 frame meanings and existing MCP tool names are not renamed within
`0.2.0-beta.*`. Breaking wire changes require a new protocol version.

## Supported in `0.2.0-beta.1`

### Execution Entries

- `oshell -c '<SOURCE>'`
- Interactive `oshell` REPL
- Human TTY syntax highlighting and deterministic completion in the REPL
- Explicit PTY execution through `--tty` and REPL `tty`
- Protocol v2 over `oshell serve --stdio`
- MCP `2026-07-28` tools over `oshell --mcp` using stdio only

### Session and Process Lifecycle

- Explicit session creation, listing and closing
- FIFO execution within one session
- Bounded parallel execution across sessions
- Accepted, started, process, finished, cancelled and closed events
- Queued and running request cancellation
- Oshell-owned process listing, inspection and termination through opaque handles
- Cleanup of process groups, PTYs, artifacts and stdio sessions

### Structured Operations

- `fs.read`, `code.search`, `fs.patch`
- Full output artifacts with range and tail reads
- Persistent `cd`, `pwd`, `export`, `unset`
- Native `tx.begin`, `tx.commit`, `tx.rollback` for supported native writes
- Stable structured errors with code, message and actionable hint

### Bash-Compatible Non-Interactive Subset

- Direct executable and argv execution without a system shell
- Single and double quotes, simple backslash escapes and empty arguments
- `$VAR`, `${VAR}`, `${VAR:-default}`, `$?`
- Local command substitution
- Basic globbing and no-match literal behavior
- `;`, `&&`, `||`
- External-command pipelines
- `<`, `>`, `>>`, `2>`, `2>>`, `2>&1`
- Literal heredoc
- Basic `if/elif/else`, `for` and `while`
- Exit codes, signal-derived exit codes, timeout and cancellation

### Security and Diagnostics

- `local` mode using the caller's OS permissions
- `managed` workspace root and read/write/execute capability checks
- Managed checks for native primitives, cwd and redirection paths
- Atomic native file replacement
- `oshell doctor` for config, policy, PATH, temp, PTY and dependencies
- Explicit warning that managed external execution is cooperative policy, not an
  OS sandbox

## Required Before `0.2.0-beta.1`

- Add ANSI/CR output sanitization while preserving raw bytes in artifacts.
- Return `interactive_required` when a non-PTY command is detected waiting on
  terminal input, rather than relying only on timeout.
- Publish versioned protocol-v2 frame schemas and MCP tool schemas.
- Add release archive, checksums and reproducible local installation.
- Keep the uncompressed release binary at or below `10 MiB`; fail the release
  above that limit and warn above `9.5 MiB`.
- Avoid duplicate dependency versions and measure the release-size delta for
  every new crate or enabled feature.
- Document supported/unimplemented behavior in one public source of truth.
- Pass macOS and Linux lifecycle, protocol, MCP and Alpha acceptance gates.
- Have no known P0 or P1 defect.

## Explicitly Not in `0.2.0-beta.1`

- Complete Bash or POSIX compatibility
- Functions, arrays, associative arrays and aliases
- `case`, `until`, subshells or command grouping
- General fd duplication beyond `2>&1`
- Here-strings, expanded heredocs, `<<-` and process substitution
- Brace expansion, `extglob`, advanced parameter expansion and `IFS` behavior
- Background jobs, `jobs`, `fg`, `bg` or `wait`
- Bash/Zsh startup files or plugin ecosystems
- ANSI-triggering terminal emulation beyond sanitized output
- OS-level filesystem or network sandboxing
- Arbitrary PID control
- Windows
- MCP Streamable HTTP, resources, prompts, sampling or elicitation
- Desktop UI, automatic updates or package signing
- IDE, LSP, tree-sitter, project-wide semantic completion or model-generated
  inline suggestions

Unsupported syntax and operations must return a structured error. They must not
fall back to a system shell.

## Post-Beta Order

1. **OS sandbox track:** enforced filesystem, network, identity, process,
   resource and approval boundaries.
2. **Real workflow evidence:** collect supported coding, build, test, search and
   automation workflows before adding more Bash syntax.
3. **Evidence-driven Bash additions:** prioritize `case`, `until`, functions,
   basic fd operations, `[[ ]]`, `set` and `trap` only when they unblock those
   workflows.
4. **Low-priority compatibility:** arrays, process substitution, job control,
   aliases and startup scripts remain deferred until demand and determinism are
   demonstrated.

## Scope Decision Rule

“Bash supports it” is not a sufficient reason to implement a feature. A new
capability must identify a concrete user workflow, preserve the AI-first
contract, return deterministic structured errors, and be represented in the
capability matrix and acceptance suite.

## Dependency Rule

New dependencies must support a workflow already present in this scope, disable
unneeded default features, and be measured in the release binary. A dependency
that duplicates an existing capability or adds a second version of an
already-linked crate requires explicit justification.
