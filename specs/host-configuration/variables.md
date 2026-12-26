# Variables

`[env]` sets environment variables in the VM. A value is written in the configuration, read from a file, or
passed on from the host.

```toml
[env]
PAGER = "less"
MY_TOKEN = { file = "~/.secrets/token" }
EDITOR = { forward = true }
"RUST_*" = { forward = true }
```

A file contains only the value, and is read when the session starts. This keeps secrets out of the
configuration. The same rules for [links](files.md#links) apply as for other files. No other user of the host
can see the values.

A name with `*` at the end passes on all variables of the host that start like this. If the host does not have
a variable, nothing is passed on.

Only sessions get these variables. The VM that prepares a [dev shell](../dev-shells/preparing.md) does not.

## Priority

A variable with its full name wins over the dev shell and over hotdesk. With `false`, the session does not
have it at all.

A name with `*` only adds variables that nobody else sets. It never passes on variables of the
[agent](../agents/claude/login.md), so that no account is used by accident. With `false`, it only switches off
the same entry of a more general source.

Some variables cannot be set, because the session depends on them, such as `PATH`, `HOME` and those for the
network. Naming one is an error.
