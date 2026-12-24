# Storage

VMs are thrown away, so everything that should be reused is kept on the host. All of it
can be deleted at any time, at the cost of a slower next start. Source code never lives
here.

**Until the first cache exists, nothing is kept.** Only mounted folders, such as the project
and the agent's state, survive a session.

## Prepared dev shells

The tools of a dev shell are kept on a disk that is written once and read-only from then
on. Any number of VMs can use it at the same time. When the shell changes, a new disk is
created, and VMs that are still running keep the old one.

The host's own Nix store is not used, because macOS cannot represent all Linux packages
in it faithfully: its file names ignore upper and lower case.

## Simple cache

_Milestone "Simple cache"._

One cache with a name, for everything a project wants to keep: package downloads, build
output and so on. A project chooses the name, so projects can share a cache or have their
own.

- **Only one VM uses a cache at a time.** The user is responsible for this, and hotdesk
  refuses to attach a cache that is in use, because that would damage it.
- A second agent can use another cache or start without one.
- Changes are kept as they happen. There is nothing to save at the end.
- It grows until the user deletes it.

This is meant to be simple, not final.

## Why sharing is hard

Every VM has its own kernel, unlike containers. File locks may therefore not work between
VMs, and tools such as Cargo or Nix rely on them when several processes use one folder.
Better caches have to avoid this instead of hoping that it goes well.

## Better caches

_Milestone "Better caches"._

These are ideas and not designed yet.

- **Shared:** one folder for several VMs at once, for tools that can cope with it.
- **Snapshot:** each VM starts from a copy of a cache and may save it back when it ends.
- **Revolving:** each agent gets a folder to itself. It may be new or left over from an
  earlier agent, and hotdesk recycles them.
- **Service:** a program on the host answers requests from all VMs, for example a compiler
  cache or a package mirror. See [extensions](extensions.md).
- Build output per worktree, with a warm start for new worktrees
- Size limits and automatic cleanup
