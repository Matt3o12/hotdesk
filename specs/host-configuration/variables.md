# Variables

`[env]` sets environment variables inside the VM. Values can be literal strings, read from a file, or forwarded
from the host environment.

```toml
[env]
PAGER = "less"
MY_TOKEN = { file = "~/.secrets/token" }
LESS = { forward = true }
"RUST_*" = { forward = true }
```

The file contains only the value itself, not `NAME=value`. It is read at session start, which keeps secrets
out of the configuration file. The same [symlink rules](files.md#links) apply as for `[files]`. Other users on
the host cannot see the resolved values.

A trailing `*` forwards all host environment variables matching that prefix. If a forwarded variable is not set
on the host, nothing is passed.

These variables are only passed to sessions, never to the VM that prepares a
[dev shell](../dev-shells/preparing.md).

By default, `EDITOR` opens [your editor on the host](../vm/editor.md). If you set `EDITOR` or `VISUAL` here, programs
use that editor inside the VM instead, unless it is a
[command that opens yours](../vm/editor.md#commands-that-open-your-editor), such as `vim`.

## Variables of agents

Some variables only mean something to one agent and can contain its login, for example `ANTHROPIC_API_KEY` for
[Claude](../agents/claude/login.md#variables) and `GEMINI_API_KEY` for
[Antigravity](../agents/antigravity/login.md#variables). A session only receives those of its own agent.
Others are left out even if the configuration names them, so one file can contain the keys for both.

This also applies if the project itself needs such a variable: a program that uses the Gemini API does not
find `GEMINI_API_KEY` in a Claude session. Set the value under a name of your own, or let the program read the
key from a file.

hotdesk says which variables it leaves out if the profile or the project's file names them. For those in the
section for all sessions, it only does so if you do not use the other agent. Whoever uses both agents has the
variables of both there on purpose.

## Priority

An explicitly named variable overrides both the dev shell and hotdesk's defaults. Setting it to `false` unsets
it completely.

A wildcard entry (`*`) only adds variables that are not already set by another source. It never forwards
[agent variables](#variables-of-agents), preventing accidental credential leaks. Setting a wildcard entry to
`false` only disables the matching entry from a lower-precedence source.

Reserved variables required for the session to function—such as `PATH`, `HOME`, and networking
variables—cannot be overridden and fail with an error if named. The same applies to variables that make every program
load other code, because they would also reach the programs in the VM that the session itself needs.

## On the way into the VM

No program on the host ever gets one of these variables under its own name. A variable that a project sets can therefore
not change what a program on the host does.

If you replace `~/.bashrc` in the VM, it can always add variables for an agent. But if hotdesk sets a variable as well, the
agent gets the value from hotdesk, unless it runs in a [dev shell](../dev-shells/overview.md). In a shell, in a dev shell and
with [`hotdesk exec`](../cli/exec.md), the value from the file wins.
