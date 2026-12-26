# Git

Git works in the VM without any setup. Commits have the user's name and email, and the agent does not commit
files that the user ignores on the host.

hotdesk creates a small Git configuration for this instead of copying the user's, which often names editors
and other programs of the host.

```toml
[git]
copy-ignore = true      # the default
other-worktrees = true  # the default
```

`copy-ignore` gives the VM a copy of the user's global ignore file. `other-worktrees` decides whether the
agent can read the [other worktrees](../vm/mounts.md#the-project) of the repository.

## Identity

Commits have the identity that Git on the host uses for the project and for each mounted repository, so
different identities stay apart. Repositories inside of these have the same identity. New ones elsewhere in
the VM use the global identity. If there is none, commits fail.

## Differences from the host

Commits and tags are not signed, because the key is only on the host. hotdesk also passes on no credentials
for a remote repository, so the user pushes from the host.

Aliases and other preferences are missing. Users who want them can [copy a file](files.md) to `~/.gitconfig`
in the VM. It wins over the configuration of hotdesk, but cannot switch on signing.

## Safety

An agent can change the configuration of a repository, and Git runs programs that are named there. hotdesk
only uses Git on the host in ways that run none of them.

Only the user's own configuration decides which ignore file is copied, because an agent could make the
project's configuration name any file. If an agent can change a file of the user's configuration that could
lead to this setting, or a [link](files.md#links) on the way to the ignore file, the session starts without the ignore
file, and hotdesk says why. The ignore file itself can be in a folder that an agent can write to.

A repository can have an identity of its own, but only in its own files. What its configuration includes from
elsewhere does not count, and hotdesk says so, because an agent could otherwise show the next VM a name or
email from another file of the user. Conditions in the user's own configuration work as usual.

One gap is known. If the user's own Git configuration is in a folder that an agent can write to, such as a
project with dotfiles, the agent can choose the name and email of the next VM. It can also take them from any
file of the user that is written like a Git configuration. The configuration should therefore not be in such a
folder.
