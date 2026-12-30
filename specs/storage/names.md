# Names of stored data

hotdesk stores data for projects, repositories, and worktrees on the host. Rather than using raw paths as
filenames—which contain slashes and can exceed length limits—it computes a deterministic name:

```
v1-HASH
```

- **`HASH`** is the SHA3-256 hash of what the data belongs to. For a project, that is its full path with
  symlinks resolved. [Caches](caches/sharing.md) also include the cache key and worktree, and an agent's state
  also includes the agent. For a [remote flake's](../dev-shells/remote.md#where-the-commit-is-stored) dev
  shells, it is the flake address.
- **`v1`** versions both the naming scheme and the storage format together. If either changes, the version
  number increments so hotdesk never misreads older data. Each kind of data is versioned independently—for
  example, prepared dev shells use `v2`.

A repository is always identified by the path of its main worktree, so all worktrees share the same data.
[Accepted project files](../configuration/project-files.md#how-answers-are-stored) are the one exception: each
worktree has its own file, keyed by its own folder path.

This scheme applies to caches, Docker images, Nix builds, prepared [dev shells](../dev-shells/preparing.md),
VM-only agent states, [accepted project files](../configuration/project-files.md#how-answers-are-stored),
[project group](../configuration/project-groups.md) assignments, and
[trust prompt](../agents/claude/trust.md) answers.

## Mismatches and version changes

A hash alone is not a security check, because anyone who knows the path can compute it. hotdesk therefore
stores the full path alongside the data and verifies that it matches on read.

If the stored path does not match, or the version is unknown, hotdesk ignores the data and asks again,
rebuilds, or re-downloads what is missing. Where ignoring a missing record could expand permissions—as with
project groups—hotdesk refuses to start the session instead. The same applies to agent states, because they
cannot be recreated.

If hotdesk cannot verify who owns an entry (for example, because permissions prevent reading the stored path),
it reports the error and leaves the data untouched rather than deleting it.

Writing a new answer replaces any saved answer from an older version, so a revoked permission cannot return.
Data written before this naming scheme was introduced is not migrated and stays on disk until you delete it.

## Downloads

Agent publishers choose which hash algorithm verifies their downloads, so downloaded agents use whatever
algorithm the publisher specifies instead of SHA3-256.
