# Known Limitations

- Windows is not supported.
- No Bash/Zsh startup scripts, plugins or aliases.
- Functions, arrays and job control are not implemented.
- Generic fd duplication beyond `2>&1` is not implemented.
- Heredocs are literal; parameter expansion and `<<-` are not implemented yet.
- The managed `ExecuteCommand` capability is not an OS sandbox.
- Transactions automatically cover native `fs.patch`; arbitrary external
  command side effects are not rolled back.
- MCP is stdio-only and excludes resources, prompts, sampling and Streamable HTTP.
- Desktop UI and automatic updates are outside this Alpha.

Unsupported syntax must fail with a structured error. Do not silently route it
through Bash.
