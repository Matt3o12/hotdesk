# Preparing a dev shell

A [dev shell](overview.md) is prepared once before the first session that needs it, so subsequent sessions
start without invoking Nix. Preparation can take a few minutes, and progress is shown live.
There is no time limit for Nix, even if it prints nothing for a long time. Ctrl+C stops the preparation.

Prepared shells are mounted read-only, so concurrent sessions can share the same shell without interfering
with one another. hotdesk [stores each shell](storing.md) separately from the VM's base system.

## Protection of the host

Because an agent may have modified the flake, the host never evaluates it directly. Instead, hotdesk prepares
the shell inside a dedicated, isolated VM.

That preparation VM receives only a read-only copy of the flake (Git-tracked files, the files of
[a commit](versions.md), or the whole folder without Git) and any
[binary caches](../extensions/nix.md#binary-caches) from the configuration. It does not receive:

- an agent or any user secrets
- Git metadata or other project files
- configured mounts, files, environment variables, or other extensions
- caches, Docker images, or Nix builds [stored by earlier sessions](../storage/overview.md#who-can-change-what)

It does see the packages of an [earlier shell](#packages-from-earlier-shells) of the same project, so that Nix can
use them again.

The flake itself is never modified. If its lock file is missing or incomplete, Nix resolves the missing inputs
and those versions remain until the shell is prepared again. `nixConfig` settings in the flake are accepted,
but only affect shells built from that flake.

The host's own Nix store is not reused because macOS filesystems are usually case-insensitive and cannot
represent all Linux packages.

## Who shares a shell

All worktrees of a repository share the prepared shells of its flake. Multiple projects pointing to the same
external flake also share its shells. Two separate repositories with identical flakes do not share prepared
shells, preventing one repository's flake from influencing another's.

A prepared shell contains nothing from the project beyond the files the shell itself references.

hotdesk keeps [several versions](storing.md#how-long-shells-are-kept) of a shell, so switching branches does not force
constant rebuilds. Interrupted or failed preparations are never reused.

## When a shell is prepared again

hotdesk automatically re-prepares a shell when the files defining it change. Upgrading hotdesk normally does
not require re-preparing shells, even when the upgrade brings a new VM image. Shells are only rebuilt after an
upgrade if the VM's CPU architecture changed or the new version uses a different [storage format](storing.md).

hotdesk cannot detect every possible dependency—for example, a flake that only checks whether a file
exists. Pass `--refresh-dev-shell` to rebuild the shell from scratch.

If a shell copies the entire project source into its build inputs, nearly every edit will trigger a rebuild;
hotdesk warns when this happens.

## Packages from earlier shells

When rebuilding, Nix does not start from scratch: it reuses unchanged packages from an earlier version of the
same shell and only builds or downloads what changed. If no earlier version of that shell exists, it reuses
packages from another shell in the same project.

This also means that a forged package can spread. An agent can change the flake so that it replaces a package
while the shell is prepared, and Nix cannot tell that from the real one. Every following version of the shell
takes the forged package over if it still needs that package, even after the flake is back to normal. So can other
shells of the same project: a forged package from `ci` can end up in `agent`. Other projects are not affected.

`--refresh-dev-shell` reuses nothing, so the new shell is free of such packages. It only replaces the stored
version that fits the flake as it is now. Other versions, and other shells of the project, stay
[until they expire](storing.md#how-long-shells-are-kept). A session uses them again if the flake changes back to
what they were prepared for, and a later preparation can take packages from them.

## Limits

Evaluating and building a large dev shell can require more memory than a regular session. The preparation VM
therefore gets a higher default memory limit, which the `memory` setting can raise further.
