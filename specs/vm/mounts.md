# Mounted folders

A mounted folder is a folder of the host that the VM sees live. Changes on one side are visible on the other
at once. The project is always mounted, and the user can add more folders.

Mounted folders have the same path as on the host, so that paths in messages and in the history of the agent
are right on both sides. If the path of the project contains a link, the VM uses the real path, and hotdesk
says so. What a VM creates in a mounted folder belongs to the user on the host.

## The project

The session starts in the folder in which the user has started hotdesk, and sees the whole Git worktree around
it. The agent can write to the project and to its Git data.

The other worktrees of the repository are visible but read-only, so that the agent can compare branches and
Git does not take them for deleted. The agent can also read files there that Git ignores, such as `.env`.
`other-worktrees = false` in the section [`[git]`](../host-configuration/git.md) hides them. If there are very
many, only those that were used last are visible.

## Other folders

```toml
[mounts]
notes = "~/notes"
reference = { path = "~/reference-data", read-only = true }
```

```sh
hotdesk --add-dir ~/notes --add-dir ~/reference-data:ro claude
```

These folders are writable unless the user says otherwise. The host enforces `read-only`, so not even root in
the VM can write there. An option wins over the configuration for the same folder. If two options, or two
entries, name the same folder differently, it is writable.

If a folder is a linked Git worktree, its shared Git data is mounted as well, with the same access as the
folder. Its other worktrees are not.

A writable folder can be inside a read-only one. The reverse is an error, because the VM could get around it.

## What cannot be mounted

hotdesk refuses folders that contain the whole home folder or hotdesk's own data, and system folders of the VM
or the host. On Linux, this includes everything in `/tmp`. It also refuses volumes that the platform cannot
share safely.

There is room for about 20 folders. hotdesk needs a few of them, and [caches](../storage/caches/overview.md),
[Docker images](../storage/docker.md) and [Nix builds](../storage/nix.md) count as well. Caches with the same
key count once.

## What an agent can influence

An agent can change the files with which the parts of a Git repository refer to each other. It must not use
them to make other folders of the host visible in the next VM. hotdesk therefore only follows such a reference
if the other side refers back. Otherwise, the user has to mount the Git data. A folder that is replaced while
the VM starts is not used either. These gaps are known:

- An agent can delete the `.git` of the project. The next session then takes a repository further out for the
  project. hotdesk notices this for worktrees and submodules of that repository, but an agent can hide it. It
  does not notice independent repositories inside each other.
- An agent can make the Git data claim that another folder is the main worktree. The next VM can then read
  this folder, but not write to it.
- A folder of `--add-dir` can be reached through a link that an agent can change. hotdesk says where the link
  leads. In the configuration, such a link is an error, because nobody looks at it again.

## Known problem

On a Mac, Git in the VM sometimes failed with "Permission denied" in a clone that shares files with another
repository. A plain `git clone` of a local repository creates such a clone. The cause is not known for
certain. `git clone --no-hardlinks` avoids it.
