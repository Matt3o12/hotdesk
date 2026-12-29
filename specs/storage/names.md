# Names of stored data

hotdesk stores data for projects, repositories and worktrees on the host. It finds them by a name that it can work out
again:

```
v1-HASH
```

- **`HASH`** is the SHA3-256 of what the data belongs to. For a project, this is its full path without symlinks. A path
  itself would not be a safe name, because it contains slashes and can be too long. For [caches](caches/sharing.md), the
  key and the worktree count as well, and for a state, the agent.
- **`v1`** is the version of the name and of the format together. If either changes, the number changes, so hotdesk never
  takes old data for something else.

A repository is always represented by the path of its main worktree, so that all worktrees find the same data. Accepted
project files are the exception: each worktree has its own, named after its folder.

These names apply to caches, Docker images, Nix builds, prepared [dev shells](../dev-shells/preparing.md), agents' states
for VMs only, [accepted project files](../configuration/project-files.md#how-answers-are-stored), assignments to
[project groups](../configuration/project-groups.md) and answers to [trust prompts](../agents/claude/trust.md).

## If something does not match

The hash protects nothing by itself, because everybody who knows the path can work it out. The full path is therefore
stored with the data as well, and has to match. If it does not, or if the version is unknown, hotdesk does not use the
data. It asks again, or builds or downloads what is missing. Where a missing answer would allow more, as with project
groups, no session starts. The same applies to agents' states, because they cannot be created again.

If hotdesk cannot find out whose data it is, for example because the system does not let it read the stored path, it reports
that and does not delete the data.

New answers replace those of older versions, so that an old permission cannot come back. Data from before this scheme is
not taken over. It stays until you delete it.

## Downloads

Publishers of agents decide themselves which hash proves that a download is genuine, so other algorithms are used there.
