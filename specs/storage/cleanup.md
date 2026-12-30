# Freeing space

`hotdesk cache` inspects and deletes persistent project data: caches, Docker images, and Nix builds. Prepared
[dev shells](../dev-shells/storing.md) and [installed agents](../agents/installing.md) are not included because
hotdesk [deletes old ones automatically](#automatic-cleanup).

```sh
hotdesk cache                       # list stored data and disk usage
hotdesk cache delete                # delete all stored data for the current project
hotdesk cache delete ~/old-project  # delete stored data for another project
hotdesk cache delete --key :global  # delete caches under a shared key
hotdesk cache delete --profile claude-work  # delete the caches of a profile
hotdesk cache cleanup --dry         # preview data for projects and worktrees that no longer exist
hotdesk cache cleanup --force       # delete it
```

## Size

Caches grow until you delete them or a tool inside a session cleans them up. All caches sharing a
[key](caches/sharing.md) have a combined upper limit of 256 GiB. [Nix builds](nix.md#size) have their own
separate limit.

Caches are excluded from host backups wherever the platform supports it.

## Deleting

`hotdesk cache delete` removes all stored data for a project and all of its worktrees, even if the project
folder has already been deleted. When targeting a deleted worktree directly, only that worktree's own data is
removed, because hotdesk can no longer resolve its parent repository.

Shared caches are never deleted alongside a project; delete them explicitly with `--key` or
`--profile`. `--profile shell` deletes the cache that shells without a profile share.

Deleting caches does not disrupt running sessions. Active sessions keep using their in-progress copies of
caches and Docker images, but skip saving them on exit. Nix builds produced by running sessions are still
retained.

## Projects and worktrees that are gone

When a worktree is deleted and Git no longer knows about it, its caches are automatically cleaned up at the end
of a later session in the same repository. A worktree on a disconnected external drive therefore keeps its
caches as long as Git still tracks it. Although an agent can edit Git's worktree list, that can only affect
caches within its own repository.

When an entire project is removed, its stored data remains until you run `hotdesk cache cleanup --force`. That
command deletes data for every project and worktree whose folder is missing—including those on disconnected
drives and worktrees still known to Git. Run with `--dry` first to preview what will be removed.

## Automatic cleanup

| Data                                                                                    | Deleted automatically                                                                                      |
| --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [Dev shells](../dev-shells/storing.md#how-long-shells-are-kept), newest version of each | After 90 days without use                                                                                  |
| Dev shells, older versions                                                              | After 7 days without use, or beyond 4 per project                                                          |
| System images with [updates](../updates.md#the-system-of-the-vms)                       | 1 day after they are replaced or last used                                                                 |
| System images that came with hotdesk                                                    | After 2 days without use, usually after an upgrade of hotdesk                                              |
| [Agents](../agents/installing.md#download)                                              | 1 day after a newer channel version replaces them; 30 days without use for an exact version or Nix package |
| [Nix builds](nix.md#size)                                                               | Least recently used entries once a repository exceeds roughly 10 GB                                        |
| Caches of a deleted worktree                                                            | At the end of a later session in the same repository                                                       |
| Other caches and Docker images                                                          | Never                                                                                                      |

hotdesk checks dev shells, system images, and agents for expiration whenever any session starts, in any
project.
