# Known Limitations

- Windows is not supported.
- Bash/Zsh/fish startup files and plugin syntax are not loaded.
- Osh-native `~/.oshrc` supports `export`, `source`, aliases,
  abbreviations and prompt templates.
- Functions, arrays and zsh plugin configuration are not implemented.
- Human REPL job control supports `&`, `jobs`, `fg`, `bg`, Ctrl-Z, `wait`,
  `disown` and `kill -SIGNAL %N`.
- `.osh` scripts support background jobs, job queries, signals, wait and
  disown, but script positional parameters and reattaching detached jobs from a
  later Osh process are not implemented.
- Disowned jobs survive shell exit and are reaped by the operating-system
  supervisor. Their captured output and terminal handles do not survive.
- Generic fd duplication beyond `2>&1` is not implemented.
- Heredocs are literal; parameter expansion and `<<-` are not implemented yet.
- The managed `ExecuteCommand` capability is not an OS sandbox.
- Transactions automatically cover native `fs.patch`, `fs.write`, `fs.delete`,
  `fs.mkdir`, `fs.move` and `fs.copy`; created files and empty directories are
  removed, while deleted or moved files are restored during rollback. Arbitrary
  external command side effects are not rolled back.
- MCP is stdio-only and excludes resources, prompts, sampling and Streamable HTTP.
- Desktop UI and automatic updates are outside this Alpha.

Unsupported syntax must fail with a structured error. Do not silently route it
through Bash.
