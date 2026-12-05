# ADR-0008: Interactive Background Jobs

- 状态：已接受
- 日期：2026-12-05

## Background

The HumanTerminal profile needs background execution without duplicating command
semantics in the REPL. A blocking line editor also means a single-thread Tokio
runtime cannot start or supervise a job while waiting for the next prompt.

## Decision

Parser and Execution IR represent `&` explicitly. A background marker applies
to its complete AND-OR list, so `a && b & c` starts `a && b` as one job and
runs `c` in the foreground.

The `osh-shell` crate owns the JobTable:

- IDs use the human-facing `%N` form;
- states are `Running`, `Stopped` and `Done`;
- each entry records the originating session, request, command text and start
  time;
- `wait` consumes a completed result and removes its entry;
- `disown` removes tracking while leaving an already-running task alone.

The initial integration is Human REPL only. A background segment runs through
the same `Engine` and cloned `Session` in Captured mode. This isolates shell
state changes from the parent session without creating a second command
interpreter.

The CLI uses two Tokio worker threads so background tasks can run while
Rustyline blocks waiting for input. This is an execution requirement, not a
concurrency tuning knob.

`kill %N` resolves the job's registered request through `ProcessRegistry`.
Osh signals only process groups that Osh started. The default signal is
SIGTERM; `kill -9 %N` uses SIGKILL. Bare system PIDs remain outside the job
control interface.

Machine surfaces (`-c`, JSON, stdio and MCP) continue to reject background
programs. They must not create work that outlives their request lifecycle.

## Not Yet Implemented

- `fg`, `bg`, Ctrl-Z suspension and terminal foreground-group transfer.
- True SIGTTIN/SIGTTOU behavior for interactive background jobs.
- A detached supervisor that lets disowned jobs survive shell-process exit.
- Job control inside non-interactive scripts.
- Full shell-exit policy for every tracked job state.

These are required before the `0.3.0` job-control acceptance gate is complete.
The current implementation is a reviewable foundation, not the final terminal
controller.

## Consequences

- Background commands share the ordinary Engine, policy checks, result schema
  and process registry.
- The REPL remains responsive without command-name allowlists or shelling out
  to another shell.
- Process ownership stays explicit and no arbitrary-PID API is introduced.
- Multi-thread scheduling exposes protocol response-order assumptions in tests;
  clients must correlate responses by request ID.
