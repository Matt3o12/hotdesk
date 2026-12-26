# Preparing a dev shell

A [dev shell](overview.md) is prepared before the first session that needs it, so that later sessions start
without any work for Nix. This can take minutes, and the user sees what is happening.

Each session gets its own copy of the prepared shell. Sessions can use it at the same time, and none can
change it for others.

## Protection of the host

An agent may have changed the flake, so the host does not run it. The shell is prepared in a VM of its own.

This VM gets a read-only copy of the flake: the files that Git knows, or the whole folder without Git. It also
uses the [binary caches](../extensions/nix.md#binary-caches) in the configuration. It does not get:

- an agent, or any secrets of the user
- the Git data, or anything else of the project
- mounted folders, files, variables or other extensions from the configuration
- anything that a [session has stored](../storage/overview.md#who-can-change-what)

The flake itself is never changed. If its lock file is missing or incomplete, Nix chooses the versions, and
they stay until the shell is prepared again. Settings for Nix in the flake are accepted, but only have an
effect on the shells of this flake.

The host's own Nix store is not used, because macOS cannot represent all Linux packages in it: its file names
usually ignore upper and lower case.

## Who shares a shell

All worktrees of a repository share the shells of its flake. If several projects use a flake outside of them,
they share its shells as well. Two repositories with a copy of the same flake do not, because a flake could
otherwise influence the shells of others.

A prepared shell contains nothing of the project except files that the shell itself uses.

A few shells are kept for each project, because branches can need different ones. hotdesk removes those that
nobody has used for a while. An interrupted or failed preparation is never reused.

## When a shell is prepared again

hotdesk prepares a shell again if the files that define it have changed, and sometimes after an update of
hotdesk. It cannot notice every change, for example if a flake only asks whether a file exists.
`--refresh-dev-shell` then prepares the shell again from scratch.

If a shell is built from the whole project, almost every change makes this necessary. hotdesk points that out.

## Limits

Preparing a large shell can need more memory than a session. The VM for it therefore has more, and the setting
`memory` can raise that.
