# Milestone: 0.2.0-beta.1 — First Public Release

- 状态：规划中
- 基线：`0.2.0-alpha.4`

## Goal

Prepare the existing Alpha.4 engine for the first public release without
expanding the Bash compatibility surface.

## Workstreams

1. **AI output contract**: ANSI/CR sanitization with raw artifact preservation.
2. **Human TTY Layer**: implemented with shell syntax highlighting,
   deterministic completion and structured-result rendering; remaining work is
   final cross-platform documentation and release verification.
3. **Hang prevention**: non-TTY `interactive_required` detection.
4. **Interface publication**: versioned protocol-v2 and MCP tool schemas.
5. **Distribution**: archive, checksums, install verification and documented
   rollback. Enforce the `9.5 MiB` warning and `10 MiB` failure budget.
6. **State consistency**: product scope, README, architecture, ADRs, capability
   matrix and release notes.
7. **Cross-platform gate**: macOS arm64 and Linux aarch64 run lifecycle,
   protocol, MCP and human Alpha acceptance.

## Exit Gate

- No new Bash syntax or Primitive families.
- No known P0/P1 defects.
- Public scope lists every supported and unsupported contract.
- `0.2.0-beta.1` release artifacts build from a clean checkout.
- Existing Alpha.4 protocol and MCP tools remain compatible.
- macOS and Linux release binaries remain at or below `10 MiB`.

The Fish-class daily Human Shell is not part of this milestone. It starts after
the Beta baseline and is tracked in
[human-shell-0.3.md](human-shell-0.3.md).
