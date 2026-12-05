# Repository Guidelines

## Project Structure & Module Organization

`oshell` is a Rust 2024 Cargo workspace. Shared dependencies, versions, and lints
live in the root `Cargo.toml`; `rust-toolchain.toml` pins the compiler.

- `crates/oshell-protocol/` and `oshell-parser/`: execution contracts, Execution
  IR, lexer, parser, and AST.
- `crates/oshell-engine/`: sessions, request lifecycle, scheduling, and
  interpretation.
- `crates/oshell-primitives/` and `oshell-runtime/`: filesystem operations,
  process/PTY adapters, sanitization, and guards.
- `crates/oshell-mcp/`: the `rmcp` stdio adapter over the shared session manager
  and engine.
- `crates/oshell-cli/`: the `oshell` binary, REPL, protocol-v2 stdio server, and
  MCP composition root.

`PROJECT_CONTEXT.md` defines the target architecture and roadmap. The current
tree implements the Alpha.4 session/process, protocol-v2, and MCP slice; target
modules that do not exist remain explicitly documented as future work. `.zed/`
contains ignored local editor configuration.

`docs/product-scope.md` is the normative supported/unsupported boundary for the
first public release, `0.2.0-beta.1`. Do not infer new scope from Bash parity.
Release binaries have a hard 10 MiB limit; run `scripts/check-size.sh` after
release builds and report size impact when adding dependencies or features.
Human REPL highlighting, completion and rendering are governed by ADR-0006 and
must remain presentation-only; never add ANSI to JSON, stdio or MCP.

Before architectural changes, read `docs/adr/` and
`docs/architecture/dual-mode-shell-engine.md`.

Before starting new feature work, check
`docs/roadmap/human-trial-alpha.md`. Work that does not move the repository
toward that milestone needs an explicit priority decision.

Oshell is AI-first. Resolve design conflicts in this order: correctness and
determinism; AI execution efficiency; Bash capability coverage; human
readability. Structured operations use schema-bound requests that enter one
Execution IR directly. POSIX text is parsed in Rust and lowers to the same IR.
Adapters must not implement command semantics or require a custom AI-authored
text DSL. Update `docs/compatibility/bash-capability-matrix.md` when changing
compatibility state.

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
cargo run -p oshell-cli --bin oshell -- --help
```

Use `cargo run -p oshell-cli --bin oshell -- -c 'printf hello'` for the current
one-shot execution slice.

## Coding Style & Naming Conventions

Use four-space Rust indentation and two spaces for JSON, YAML, and Markdown.
Format with `rustfmt` and resolve Clippy warnings. Use `snake_case` for
functions/modules, `PascalCase` for types, and `SCREAMING_SNAKE_CASE` for
constants. Name packages `oshell-*` and the executable `oshell`. Reuse
dependencies from `[workspace.dependencies]`.

Never invoke `sh` or `bash` in production execution paths. Execute binaries
directly or use native Rust/syscall APIs. Libraries return structured
`thiserror` errors; `oshell-cli` may use `anyhow`. Do not panic for expected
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
