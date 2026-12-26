# Variables

`[env]` sets environment variables inside the VM. Values can be literal strings, read from a file, or forwarded
from the host environment.

```toml
[env]
PAGER = "less"
MY_TOKEN = { file = "~/.secrets/token" }
EDITOR = { forward = true }
"RUST_*" = { forward = true }
```

The file contains only the value itself, not `NAME=value`. It is read at session start, which keeps secrets
out of the configuration file. The same [symlink rules](files.md#links) apply as for `[files]`. Other users on
the host cannot see the resolved values.

A trailing `*` forwards all host environment variables matching that prefix. If a forwarded variable is not set
on the host, nothing is passed.

These variables are only passed to sessions, never to the VM that prepares a
[dev shell](../dev-shells/preparing.md).

## Priority

An explicitly named variable overrides both the dev shell and hotdesk's defaults. Setting it to `false` unsets
it completely.

A wildcard entry (`*`) only adds variables that are not already set by another source. It never forwards
[agent variables](../agents/claude/login.md), preventing accidental credential leaks. Setting a wildcard entry
to `false` only disables the matching entry from a lower-precedence source.

Reserved variables required for the session to function—such as `PATH`, `HOME`, and networking variables—cannot
be overridden and fail with an error if named.
