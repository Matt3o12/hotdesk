# Git

Git works inside the VM without any setup. Commits use the user's name and email, and the agent respects the
user's global ignore rules from the host.

Rather than copying the user's full Git configuration—which often references host-only editors, credential
helpers, or tools—hotdesk generates a minimal configuration inside the VM.

```toml
[git]
copy-ignore = true      # default
other-worktrees = true  # default
```

`copy-ignore` copies the user's global ignore file into the VM. `other-worktrees` controls whether the agent
can read the repository's [other worktrees](../vm/mounts.md#the-project).

## Identity

Commits use the Git identity configured on the host for the project and for each mounted repository, keeping
different identities separate. Nested repositories inherit the enclosing repository's identity; new
repositories created elsewhere in the VM use the global identity (or fail to commit if none is set).

## Differences from the host

Commits and tags are not signed, because signing keys stay on the host. hotdesk also does not forward remote
credentials, so pushing happens from the host.

Aliases and other personal preferences are not copied. If you want them, [copy a file](files.md) to
`~/.gitconfig` in the VM; it overrides hotdesk's generated config, though it still cannot enable signing.

## Safety

Because an agent can edit a repository's Git config—and Git executes arbitrary commands configured there—hotdesk
invokes Git on the host only in ways that never run configured hooks or programs.

Only the user's own Git config is consulted to locate the global ignore file, preventing a repository config
from pointing hotdesk at an arbitrary host file. If an agent can modify a user config file that could determine
this setting, or a [symlink](files.md#links) along the path to the ignore file, hotdesk skips it, explains why,
and starts without it. The ignore file itself may reside in a folder writable by an agent.

A repository can define its own Git identity, but only directly inside its own config files. Any external file
it includes is ignored (with a warning), because an agent could otherwise expose a name or email from another
host file to the next VM. Conditional includes in the user's own Git config work as usual.

One known gap remains: if the user's own Git config lives inside a folder writable by an agent (such as a
dotfiles repository opened as a project), the agent can control the name and email used in the next VM, or pull
them from any Git-formatted file on the host. Keep your personal Git config outside agent-writable folders.
