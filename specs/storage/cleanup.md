# Freeing space

`hotdesk cache` shows and deletes what is kept for projects: caches, Docker images and Nix builds. It does not
include prepared [dev shells](../dev-shells/preparing.md). hotdesk removes old ones by itself.

```sh
hotdesk cache                       # what is kept, and how much space it takes
hotdesk cache delete                # everything of the current project
hotdesk cache delete ~/old-project  # everything of another project
hotdesk cache delete --key :global  # the caches that all projects share
hotdesk cache cleanup --dry         # what belongs to projects and worktrees that no longer exist
hotdesk cache cleanup --force       # delete that
```

## Size

A cache grows until the user deletes it or a tool in a session deletes something in it. All caches with the
same [key](caches/sharing.md) can take up to 256 GiB together. [Nix builds](nix.md#size) have a limit of their
own.

Caches are not part of the host's backups, as far as the platform allows that.

## Deleting

`hotdesk cache delete` deletes everything of a project and its worktrees. The folder does not have to exist
any more. For a worktree that is gone, only what belonged to it is deleted, because nothing leads from there
to the project.

Caches that several projects share are never deleted with a project, only by naming their key.

Sessions that still run are not disturbed. They keep their copy of a cache or of the Docker images, but do not
bring it back when they end. What Nix builds in them is still kept.

## Projects and worktrees that are gone

The caches of a deleted worktree are deleted at the end of a later session in the same repository. The folder
has to be missing, and Git must not know the worktree any more. A worktree on a disk that is not connected
therefore keeps its caches. An agent can change what Git knows, but this only affects caches of its own
repository.

If a whole project is gone, its data stays until the user runs `hotdesk cache cleanup --force`. This command
deletes the data of every project and worktree whose folder is missing. That includes those on a disk that is
not connected, and worktrees that Git still knows. `--dry` shows first what would be deleted.
