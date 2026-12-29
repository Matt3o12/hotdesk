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
can read the repository's [other worktrees](../vm/mounts.md#other-worktrees).

## Identity

Commits use the Git identity configured on the host for the project and for each mounted repository, keeping
different identities separate. Nested repositories inherit the enclosing repository's identity; new
repositories created elsewhere in the VM use the global identity (or fail to commit if none is set).

## Differences from the host

Commits and tags are not signed, because signing keys stay on the host. hotdesk also does not forward remote
credentials, so pushing happens from the host.

Aliases and other personal preferences are not copied. If you want them, [copy a file](files.md) to
`~/.gitconfig` in the VM; it overrides hotdesk's generated config, though it still cannot enable signing.

## Git LFS

Git LFS works without any setup. Repositories that do not use it are left alone.

In a repository that uses it, Git LFS adds its hooks, often as soon as Git looks at the files. They stay after
the session. If the host has no Git LFS, `git push` then fails there with a message, until the user installs Git
LFS or deletes the hook. This also prevents pushing a commit without its large files.

Large files that the repository does not have yet come from its LFS server. Without a login, a private server
refuses them. Git then reports an error for each of these files, but still completes the checkout. The small
pointer files stay in the project, also on the host, and Git shows them as unchanged. Where the server can be
reached with a login, `git lfs pull` gets the content.

In a repository that is [mounted read-only](../vm/mounts.md#other-folders), Git LFS cannot write its temporary
files. If the repository uses Git LFS, commands such as `git status` can therefore fail.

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

Git on the host has no such protection when you run it yourself. The VM can write to the project's `.git`, and Git runs
programs that a repository names in its hooks and its configuration. An agent can therefore make Git run a program on
your computer the next time you use it in that project, and `git status` is enough. hotdesk cannot prevent this as long
as the VM shares the repository with the host: an agent can become root in the VM and undo a read-only mount there. If
you do not trust what an agent has done, look at `.git/config` and `.git/hooks` before you use Git on the host.

Another known gap: if the user's own Git config lives inside a folder writable by an agent (such as a
dotfiles repository opened as a project), the agent can control the name and email used in the next VM, or pull
them from any Git-formatted file on the host. Keep your personal Git config outside agent-writable folders.

## Later

- A repository of its own for the VM, so that only commits get back to the host, and no hooks or settings
