# Seeing and freeing space

`hotdesk storage` shows everything hotdesk stores on the host and lets you delete what you no longer need:

```sh
hotdesk storage                                               # list everything and its disk usage
hotdesk storage delete                                        # delete stored data for the current project
hotdesk storage delete --project ~/old-project                # delete stored data for another project
hotdesk storage cleanup                                       # find stale data across all projects
hotdesk storage cleanup --project ~/shop --unused-for 1d      # clean up one project (unused for a day)
hotdesk storage cleanup --only dev-shells --unused-for 7d     # clean up old dev shells across all projects
```

Use `delete` when you know exactly what to remove. Use `cleanup` to search for old data. It shows what it found
and asks before it deletes anything, unless you pass `--force`. With `--dry-run`, both only show what they would
delete.

Neither command deletes agent [states](../agents/state.md) (conversations and logins). Because those cannot be
recreated, only `hotdesk state delete` removes them. Everything else can be re-downloaded, rebuilt, or
prompted for again.

Both `delete` and `cleanup` accept these options, which can be combined:

| Option             | Meaning                                                                                                                                                 |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--project FOLDER` | Limit to the project containing `FOLDER` and all of its worktrees. When omitted, `delete` targets the current project and `cleanup` checks all projects |
| `--only KIND`      | Limit to one kind of data: `dev-shells`, `caches`, `docker`, or `nix-builds`                                                                            |
| `--dry-run`        | Show what would be deleted and how much space that could free, without deleting or asking anything                                                      |

## The list

```
$ hotdesk storage
  TOTAL  DEV SHELLS   CACHES  DOCKER  NIX BUILDS   STATES  LAST USED
 23.4GB       9.3GB    4.0GB       -       9.9GB  210.0MB  in use        ~/code/shop
  4.2GB       3.1GB    1.1GB       -           -        -  40 days ago   ~/code/gone  (no longer exists)
  3.7GB           -  600.0MB   3.1GB           -        -  360 days ago  ~/code/old-shop
  2.1GB           -    2.1GB       -           -        -  1 day ago     key :global
920.0MB           -  800.0MB       -           -  120.0MB  today         profile claude-work
  2.6GB  system images
700.0MB  agents
hotdesk: up to 37.6GB. 'hotdesk storage cleanup' can free up to 7.9GB
```

All worktrees of a repository are grouped into one project row. Dev shells from an
[external flake](../dev-shells/overview.md) appear on their own line under that flake's folder (and
[remote flakes](../dev-shells/remote.md#who-shares-a-shell) under their address). An agent's own host
folder—such as `~/.claude`—is not managed by hotdesk and is not listed.

Shown sizes are upper bounds. On file systems that can clone files, such as that of macOS, stored files can
share space, so deleting one may free less than shown. Space held by a running session is only
freed once that session exits. The exception are very large states: hotdesk stops counting them after a while, so
they can be larger than shown. [`hotdesk state`](../agents/state.md) marks them with `>`. The temporary disks of
running sessions are omitted from the list because they are deleted automatically on exit.

"Last used" is when a session last started with the data, or saved it.

## Size

Caches grow until you delete them or a tool inside a session cleans them up. All caches sharing a
[key](caches/sharing.md) have a combined upper limit of 256 GiB. [Nix builds](nix.md#size) have their own
separate limit.

Caches are excluded from host backups wherever the platform supports it.

## Deleting

`hotdesk storage delete` removes the dev shells, caches, Docker images, and Nix builds for a project and all
of its worktrees, even if the project folder has already been deleted. When targeting a deleted worktree
directly, only that worktree's own caches are removed, because hotdesk can no longer resolve its parent
repository. It does not prompt for confirmation, since everything it deletes can be re-downloaded or rebuilt.
Pass `--dry-run` to see first what it would delete.

If a session is preparing a dev shell for the project, its dev shells stay, and hotdesk prints a notice.
If there was nothing else to delete, the command fails.

Shared caches used across multiple projects are never deleted alongside a project. Target them explicitly
instead:

```sh
hotdesk storage delete --key :global          # caches under a shared key
hotdesk storage delete --profile claude-work  # caches belonging to a profile
```

Use `--profile shell` to delete the cache shared by `hotdesk shell` sessions started without a profile.

Deleting does not disrupt running sessions: they keep using their own copies of caches and Docker images, and
simply skip saving them on exit. Nix builds produced by running sessions are still saved.

## Cleaning up

`hotdesk storage cleanup` finds data that is likely no longer needed, shows what it found, and deletes it once
you confirm:

```
$ hotdesk storage cleanup
4.2GB  ~/code/gone      dev shells, caches  the folder no longer exists
3.7GB  ~/code/old-shop  caches, Docker      unused for 360 days
    -  ~/code/gone      project group work  the folder no longer exists
hotdesk: the states of 1 folder that no longer exists stay. 'hotdesk state' shows them
Delete this and free up to 7.9GB? [y/N]
```

It looks for two categories of data:

- **Missing folders**, regardless of age. This includes saved answers for those folders, such as their
  [project group](../configuration/project-groups.md#changing-an-answer) and
  [accepted project files](../configuration/project-files.md#how-answers-are-stored).
- **Data unused for 90 days.** Each kind of data and each cache key is tracked separately, so an old
  worktree's caches can be cleaned up while active ones remain. Saved answers do not expire by age and are not
  included here.

Data in use by a running session is never deleted. hotdesk checks that again after your answer, so whatever a
session has started to use while you were reading the list stays as well. The same goes for the dev shells of a
project that is preparing one at that moment, which `--dry-run` cannot know in advance. In the end, hotdesk says
how much it really deleted. System images and agents do not count as
in use, because each session has its own copy.

If a deleted worktree's folder is gone but Git still knows it, the list says so. This is a hint that the worktree may
only be on a drive that is not connected.

Use `--unused-for` to change the 90-day threshold (for example, `7d`; minimum `1d`). The threshold applies to
everything `cleanup` inspects:

- **Dev shells:** even the most recent version of a shell is removed if it has gone unused for that long,
  meaning the next session must prepare it from scratch.
- **System images and agents:** older ones are included as well. The image of the installed hotdesk version, the
  [updated system](../updates.md#the-system-of-the-vms) that new sessions use, and the newest version of each agent
  are always kept.
- **Missing folders:** always included, regardless of `--unused-for`.

With `--project`, `cleanup` checks only that project; shared caches, system images, and agents are untouched.
If the project folder no longer exists, all of its stored data is included; otherwise, data from deleted
worktrees and anything exceeding the age threshold are included. The exception are the project groups of deleted
worktrees, because hotdesk does not know any more to which project they belonged. Only `cleanup` without
`--project` finds them. If the folder no longer exists or you name the address of a remote flake, and nothing is
stored for it, the command fails, because that is probably a typo.

With `--only`, saved answers, system images, and agents are left untouched.

Pass `--force` to skip the confirmation prompt (useful in scripts). Without an interactive terminal and
without `--force`, hotdesk prints the list, deletes nothing, and exits with an error. To only see the list, pass
`--dry-run`, which also works without a terminal and is not an error. It cannot be combined with `--force`.

Note that a folder on a disconnected external drive looks missing to hotdesk. Review the list before
confirming, or reconnect the drive first. If you delete too much, nothing is lost for good, but hotdesk has to
prepare, download, or ask again, which can take hours.

A session can give the folder with its project's Nix builds a date in the future, so that `cleanup` never finds them
unused; their [size limit](nix.md#size) still applies, and `hotdesk storage delete` still removes them.

## Automatic cleanup

| Data                                                                                    | Deleted automatically                                                                                      |
| --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| [Dev shells](../dev-shells/storing.md#how-long-shells-are-kept), newest version of each | After 90 days without use                                                                                  |
| Dev shells, older versions                                                              | After 7 days without use, or beyond 4 per project                                                          |
| System images with [updates](../updates.md#the-system-of-the-vms)                       | 1 day after they are replaced or last used                                                                 |
| System images that came with hotdesk                                                    | After 2 days without use, except for the one of the installed hotdesk version                              |
| [Agents](../agents/installing.md#download)                                              | 1 day after a newer channel version replaces them; 30 days without use for an exact version or Nix package |
| [Nix builds](nix.md#size)                                                               | Least recently used entries once a repository exceeds roughly 10 GB                                        |
| Caches of a deleted worktree                                                            | At the end of a later session in the same repository                                                       |
| Other caches and Docker images                                                          | Never                                                                                                      |
| Saved answers (project groups, accepted project files)                                  | Never                                                                                                      |
| [Agent states](../agents/state.md#deleting)                                             | Never                                                                                                      |

hotdesk checks dev shells, system images, and agents for expiration in the background whenever any session
starts, in any project.

### After deleting a worktree

Caches using the [`:worktree`](caches/sharing.md) key are removed automatically at the end of a later session
in the same repository, once Git no longer tracks the worktree. `git worktree remove` unregisters it
immediately; if you only delete the folder, Git keeps track of it until `git worktree prune` runs, so a
worktree on a disconnected drive keeps its caches. Although an agent can edit Git's worktree list, that can
only affect caches within its own repository.

All other stored data belongs to the whole repository because its worktrees share it. Any dev shell only the
deleted worktree used expires on the normal schedule above.

### After deleting a project

A deleted project's dev shells expire automatically on the normal schedule, since expiration depends only on
last use. Everything else—caches, Docker images, Nix builds, and saved answers—remains until you run
`hotdesk storage cleanup`. hotdesk cannot tell a deleted folder apart from one on a disconnected drive, and
guessing wrong could cost hours of downloads and builds, so cleanup is left to you.

[`hotdesk doctor`](../cli/doctor.md) reports data left behind by missing folders.
