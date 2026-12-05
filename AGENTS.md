# Repository Guidelines

## Project Structure & Module Organization

`osh` is a Rust 2024 Cargo workspace. Shared dependencies, versions, and lints
live in the root `Cargo.toml`; `rust-toolchain.toml` pins the compiler.

- `crates/osh-protocol/` and `osh-parser/`: execution contracts, Execution
  IR, lexer, parser, and AST.
- `crates/osh-engine/`: sessions, request lifecycle, scheduling, and
  interpretation.
- `crates/osh-primitives/` and `osh-runtime/`: filesystem operations,
  process/PTY adapters, sanitization, and guards.
- `crates/osh-mcp/`: the `rmcp` stdio adapter over the shared session manager
  and engine.
- `crates/osh-cli/`: the `osh` binary, REPL, protocol-v2 stdio server, and
  MCP composition root.

`PROJECT_CONTEXT.md` defines the target architecture and roadmap. The current
tree implements the `0.3.0-alpha.1` rename plus the first Terminal profile
slice; target
modules that do not exist remain explicitly documented as future work. `.zed/`
contains ignored local editor configuration.

`docs/product-scope.md` is the normative supported/unsupported boundary for
`0.2.0-beta.1` and the planned `0.3.0` Human Shell. Do not infer new scope from
Bash parity.
Release binaries have a hard 10 MiB limit; run `scripts/check-size.sh` after
release builds and report size impact when adding dependencies or features.
Human REPL presentation is governed by ADR-0006. From `0.3.0`, the Human REPL is
also governed by ADR-0007 and becomes a first-class Fish-class interactive
shell; never add ANSI to JSON, stdio or MCP.

Before architectural changes, read `docs/adr/` and
`docs/architecture/dual-mode-shell-engine.md`.

Before starting new feature work, check
`docs/roadmap/human-trial-alpha.md`. Work that does not move the repository
toward that milestone needs an explicit priority decision.

After `0.2.0-beta.1`, the primary roadmap is
`docs/roadmap/human-shell-0.3.md`.

Osh is AI-first, with a first-class HumanTerminal profile planned for
`0.3.0`. Resolve machine-profile conflicts in this order: correctness and
determinism; AI execution efficiency; structured capability coverage. Within
the HumanTerminal profile, prioritize terminal correctness and daily workflow
usability before syntax breadth. Structured operations use schema-bound
requests that enter one Execution IR directly. POSIX text is parsed in Rust and
lowers to the same IR. Adapters must not implement command semantics or require
a custom AI-authored text DSL. Update
`docs/compatibility/bash-capability-matrix.md` when changing compatibility
state, and `docs/roadmap/human-shell-0.3.md` when changing Human Shell state.

Managed execution is currently a cooperative policy boundary. Enforce path and
capability checks in Engine/Primitive/Runtime code, but do not describe
`ExecuteCommand` as an OS sandbox: an explicitly authorized external process
retains the caller's operating-system permissions.

## Build, Test, and Development Commands

Run commands from the repository root:

```sh
cargo check --workspace --all-targets         # Check every crate and target
cargo test --workspace                        # Run all tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all                              # Format Rust sources
cargo run -p osh-cli --bin osh -- --help
```

Use `cargo run -p osh-cli --bin osh -- -c 'printf hello'` for the current
one-shot execution slice.

## Coding Style & Naming Conventions

Use four-space Rust indentation and two spaces for JSON, YAML, and Markdown.
Format with `rustfmt` and resolve Clippy warnings. Use `snake_case` for
functions/modules, `PascalCase` for types, and `SCREAMING_SNAKE_CASE` for
constants. Name packages `osh-*` and the executable `osh`. Reuse
dependencies from `[workspace.dependencies]`.

Never invoke `sh` or `bash` in production execution paths. Execute binaries
directly or use native Rust/syscall APIs. Libraries return structured
`thiserror` errors; `osh-cli` may use `anyhow`. Do not panic for expected
failures. Honor the workspace lints: unsafe code and `dbg!` are denied; avoid
production `unwrap()` calls.

## Testing Guidelines

Use Rust’s built-in framework; no coverage threshold is configured. Place
focused `#[cfg(test)]` tests beside implementations and integration tests under
`crates/<crate>/tests/`. Name tests descriptively, for example
`timeout_returns_interactive_hint`. Integration tests must use temporary
directories and never modify user files.

## Commit & Pull Request Guidelines

No Git history exists in this checkout to infer a convention. Use concise,
imperative subjects with a crate scope, such as
`runtime: add idle-timeout guard`. Keep unrelated changes separate.

Pull requests should state affected crates, behavior changes, tests run, and
platform-specific behavior. Link relevant issues. Include logs for runtime, PTY,
or error-handling changes; screenshots are usually irrelevant because this
project has no UI.

## Security & Configuration

Never commit credentials or generate production shell strings. Keep API keys in
environment variables. Review path-boundary and process-group cleanup whenever
changing execution or filesystem code.
