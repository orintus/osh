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

The HumanTerminal runtime gives one terminal pipeline one process group. A
foreground execution temporarily takes ownership of the controlling terminal
and restores the shell group when the command exits, stops or is cancelled.
The shell blocks SIGTTOU only around `tcsetpgrp`, then restores the thread's
signal mask.

Ctrl-Z is delivered by the terminal driver to the foreground process group and
therefore suspends the complete job. The runtime observes the stopped status,
returns terminal ownership to Osh and records a `Stopped` job.

`fg %N` transfers terminal ownership before sending SIGCONT. `bg %N` sends
SIGCONT without transferring the terminal, so a program that reads from the
terminal stops again with SIGTTIN. Both accept no specifier to select the most
recent eligible job.

Machine surfaces (`-c`, JSON, stdio and MCP) continue to reject background
programs. They must not create work that outlives their request lifecycle.

## Not Yet Implemented

- A detached supervisor that lets disowned jobs survive shell-process exit.
- Job control inside non-interactive scripts.
- User-selectable signal names beyond the current job-control set.
- Full shell-exit policy for jobs deliberately moved outside the tracked table.

These are required before the `0.3.0` job-control acceptance gate is complete.
The Human REPL job-control gate is now implemented; the remaining items are
detached-process and script semantics.

## Consequences

- Background commands share the ordinary Engine, policy checks, result schema
  and process registry.
- The REPL remains responsive without command-name allowlists or shelling out
  to another shell.
- Process ownership stays explicit and no arbitrary-PID API is introduced.
- Stopped jobs retain their registry entries until they are resumed, killed or
  cleaned up at shell exit.
- Tracked and disowned jobs are both terminated at shell exit in the current
  slice; disowned survival waits for a detached supervisor.
- Multi-thread scheduling exposes protocol response-order assumptions in tests;
  clients must correlate responses by request ID.
