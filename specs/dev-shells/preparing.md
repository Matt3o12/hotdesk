# Preparing a dev shell

A [dev shell](overview.md) is prepared once before the first session that needs it, so subsequent sessions
start without invoking Nix. Preparation can take a few minutes, and progress is shown live.
There is no time limit for Nix, even if it prints nothing for a long time. Ctrl+C stops the preparation.

Each session receives its own copy of the prepared shell. Concurrent sessions can use the same shell without
interfering with one another.

## Protection of the host

Because an agent may have modified the flake, the host never evaluates it directly. Instead, hotdesk prepares
the shell inside a dedicated, isolated VM.

That preparation VM receives only a read-only copy of the flake (Git-tracked files, the files of
[a commit](versions.md), or the whole folder without Git) and any
[binary caches](../extensions/nix.md#binary-caches) from the configuration. It does not receive:

- an agent or any user secrets
- Git metadata or other project files
- configured mounts, files, environment variables, or other extensions
- anything [stored by earlier sessions](../storage/overview.md#who-can-change-what)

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

hotdesk retains several prepared shells per project so switching branches does not force constant rebuilds, and
automatically prunes shells that have not been used recently. Interrupted or failed preparations are never
reused.

## When a shell is prepared again

hotdesk automatically re-prepares a shell when the files defining it change, and occasionally after a hotdesk
upgrade. It cannot detect every possible dependency—for example, a flake that only checks whether a file
exists. Pass `--refresh-dev-shell` to rebuild the shell from scratch.

If a shell copies the entire project source into its build inputs, nearly every edit will trigger a rebuild;
hotdesk warns when this happens.

## Limits

Evaluating and building a large dev shell can require more memory than a regular session. The preparation VM
therefore gets a higher default memory limit, which the `memory` setting can raise further.
