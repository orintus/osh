# Known Limitations

- Windows is not supported.
- No Bash/Zsh startup scripts, plugins or aliases.
- Functions, arrays and startup scripts are not implemented.
- Basic Human REPL background jobs exist, but `fg`, `bg`, Ctrl-Z and
  script-level job control are not complete. Disowned jobs still do not have a
  detached supervisor that survives shell-process exit.
- Generic fd duplication beyond `2>&1` is not implemented.
- Heredocs are literal; parameter expansion and `<<-` are not implemented yet.
- The managed `ExecuteCommand` capability is not an OS sandbox.
- Transactions automatically cover native `fs.patch`; arbitrary external
  command side effects are not rolled back.
- MCP is stdio-only and excludes resources, prompts, sampling and Streamable HTTP.
- Desktop UI and automatic updates are outside this Alpha.

Unsupported syntax must fail with a structured error. Do not silently route it
through Bash.
