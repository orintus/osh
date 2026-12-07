# Osh Human Trial Guide

## Before installation

- This is `0.2.0-alpha.4`, not a complete Bash replacement.
- Trial platform: macOS. Linux support is continuously built and tested.
- Do not use Osh as root or for irreversible system administration.

## Install

```sh
./scripts/install-local.sh
~/.local/bin/osh doctor
```

If `~/.local/bin` is not in `PATH`, add it explicitly. Osh does not edit
shell startup files.

Interactive configuration uses `~/.oshrc`:

```sh
alias ll='ls -la'
prompt '{cwd} ❯ '
```

Osh supplies platform PATH defaults automatically; `.oshrc` is for personal
overrides such as an editor, aliases and prompt.

Use `osh --config PATH` for another file or `osh --no-config` to disable
startup loading.

## Start

```sh
osh
```

Run one command:

```sh
osh -c 'printf "hello\n"'
```

Run an interactive terminal program:

```sh
osh -c 'less README.md'
```

From the REPL, external commands connect directly to the terminal.

## Trial flow

1. Search and read a symbol.
2. Patch two code locations.
3. Begin a transaction, make a failing patch, and roll back.
4. Run tests and inspect truncated logs.
5. Combine a Primitive and external commands with pipelines and redirection.
6. Open `less` or an editor with PTY and verify clean exit.
7. Trigger missing-command, timeout, path-denial and ambiguous-patch errors.

## Safety

The default profile is `local`, which retains the current user's OS
permissions. Managed mode requires `--managed --workspace-root PATH` and
explicit `--allow-read`, `--allow-write` or `--allow-exec`.

`ExecuteCommand` is a cooperative capability, not an OS sandbox.

## Reporting

Use [feedback-template.md](feedback-template.md). Include the command, expected
and actual behavior, output artifact ID if present, and reproduction steps.
Remove secrets before submitting logs.
