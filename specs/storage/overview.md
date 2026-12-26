# Storage

The VM is deleted after every session. What later sessions should not have to download or build again is kept
on the host:

| What                                              | Example                    | Who shares it                                       | When other sessions see a change |
| ------------------------------------------------- | -------------------------- | --------------------------------------------------- | -------------------------------- |
| [Prepared dev shells](../dev-shells/preparing.md) | The project's compiler     | All worktrees of the repository with its flake      | Never                            |
| [Caches](caches/overview.md)                      | Downloads and build output | All worktrees of a repository, or as their key says | From their next start            |
| [Docker images](docker.md)                        | A database for tests       | All worktrees of a repository                       | From their next start            |
| [Nix builds](nix.md)                              | Results of `nix build`     | All worktrees of a repository                       | At once                          |

None of this is the only copy of the user's work. If it is deleted, the next start or build takes longer.
hotdesk removes old dev shells by itself, and the user can [delete](cleanup.md) everything else at any time.
Files that must not be lost belong in a [mounted folder](../vm/mounts.md), such as the project.

Dev shells are prepared before a session, and Nix builds are saved while it runs. Everything else is saved
when the session [ends](../vm/ending.md). If the VM crashes or the user does not wait for the end, what is not
saved yet is lost, and what was saved before stays as it was.

## Who can change what

An agent decides what its session leaves behind, and a later session may run it. How far this reaches is
limited:

- Worktrees of a repository are not protected from each other. They share Git data that each of them can
  change anyway.
- Other projects are out of reach, unless the user gives a cache a [key](caches/sharing.md) that they share.
- The VM that prepares a dev shell gets no caches, Docker images or Nix builds. A session could otherwise
  change the dev shell of the next one.
- The host never runs what a VM has stored, and does not look into the files.

A project is known by its path. Another project that is moved there later gets what was kept for the first.
