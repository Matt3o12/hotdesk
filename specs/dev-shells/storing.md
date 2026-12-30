# How dev shells are stored

hotdesk stores each prepared [dev shell](overview.md) separately from the VM's base system, keeping only the
shell's Nix packages and environment on its own disk image. Each session boots from the current
[VM image](../vm/image.md) and attaches the shell's packages on top.

As a result, upgrading hotdesk to a newer VM image does not force every dev shell to be prepared again.

## Protection of the system

A session's operating system always comes from hotdesk's VM image, never from the VM that prepared the shell.
That VM ran a flake that an agent may have changed. Whatever the flake did to the system there is lost when the
VM is deleted.

If both the VM image and the dev shell contain a package with the same name, the session uses the one from the
image.

The stored shell is mounted read-only, so multiple sessions can share it safely at the same time. Anything a
session installs or builds with Nix goes onto its own disposable disk and is discarded on exit.

This protects the base system, not the session itself: the shell's programs and shell hook still run inside
the session, and the flake controls what they do. Nix in the session also trusts the shell's packages.

The host never mounts the disk image, because a manipulated file system could attack it.

## Where shells are stored

Prepared shells live under `~/.cache/hotdesk/dev-shells` on the host, with one folder per project. For
`/Users/you/code/shop/main` with a single prepared shell, the layout looks like this:

```
~/.cache/hotdesk/dev-shells/v2-936f15eb976cef19ec8409e7e19f3bd62fc1b542a596fd621690184e4407c1d8/
├── project                  the full path of the project
├── lock                     held while a shell is being prepared
└── 1798538102718415000/     one prepared shell
    ├── info.json            what hotdesk knows about it
    └── shell.img            its packages and environment
```

The outer folder is named after the storage format version and the SHA3-256 hash of the project's path: the
main worktree for a repository, the flake's own repository or folder for an external flake, or the
[flake address](remote.md#where-the-commit-is-stored) for a remote flake. The inner folder is named after the
timestamp when the shell was stored, in nanoseconds since 1970.

`shell.img` is an ext4 disk image containing three entries:

| Entry          | Contents                                                               |
| -------------- | ---------------------------------------------------------------------- |
| `store/`       | The shell's packages, as they are in `/nix/store`                      |
| `registration` | Package metadata for Nix: hashes and dependencies                      |
| `environment`  | Environment variables and shell hook, as output by `nix print-dev-env` |

`info.json` records what the shell was prepared for:

```json
{
  "system": "aarch64-linux",
  "folder": "",
  "name": null,
  "ref": null,
  "rev": null,
  "commit": null,
  "worktree": "/Users/you/code/shop/feature1",
  "shell": "agent",
  "programs": [
    "/nix/store/vzfqgwb9fg0ypxmpbz845qqw6gmzj5s2-cargo-1.99.1/bin/cargo"
  ],
  "files": ["flake.lock", "flake.nix"],
  "links": [],
  "folders": [],
  "state": "3697158897b3ae0a92d24fa7c5c4f10a2c90e002e5b22c1707fddcb59daa8ce2"
}
```

- `folder` is the flake's subfolder inside the project, or empty for the project root.
- `name` is the requested shell name, and `shell` is the shell that was actually selected (`name` is `null`
  here because no specific shell was requested).
- `ref` and `rev` record the requested [flake version](versions.md), when specified.
- `commit` is the commit that `ref` or `rev` led to. A session that asks for the same commit in another way can
  use the shell too.
- `worktree` is the worktree where the shell was prepared, shown in
  [the warning](refreshing.md#using-an-earlier-shell) when a session falls back to an older shell.
- `files`, `links`, and `folders` list everything Nix read from the flake, and `state` is the SHA-256 hash of
  their contents. hotdesk uses this to detect when a shell [has changed](preparing.md#when-a-shell-is-prepared-again)
  without invoking Nix.

The modification time of `info.json` records when a session last used the shell.

If the flake has no dev shell, hotdesk stores that answer too, without a `shell.img`.

Shells stored in an older format are no longer used and are deleted automatically.

## How long shells are kept

A project can have several shells (such as `agent` and `ci`) and several versions of each. Two versions belong
to the same shell when they share the same flake subfolder, shell name, `ref`, and `rev`. hotdesk keeps the
version used last longer than the others:

| Shell versions                           | Kept until                                       |
| ---------------------------------------- | ------------------------------------------------ |
| Most recently used version of each shell | Unused for 90 days                               |
| Older versions across the project        | Unused for 7 days, keeping at most 4 per project |

Preparing a shell counts as using it, so any project you have worked on in the last 90 days always keeps at
least one prepared version.

hotdesk deletes expired shells whenever any session starts, regardless of which project it
is for. Running sessions are unaffected.

## Limits

- Nix normally builds packages in a sandbox, where they cannot see the rest of the VM's system, but a flake can
  switch this off for a package. Such a package may depend on files from the VM image it was built on and stop
  working after an image upgrade. A normal refresh reuses existing packages, so rebuild the shell
  [from scratch](refreshing.md#rebuilding-from-scratch) if this happens.
- A session only has what the shell needs to run, not what was needed to prepare it. Running `nix develop` for
  the same flake inside a session downloads the flake's inputs again.
- The kernel of each session's VM mounts the shell's disk, whose file system a flake could have forged. An error
  in the kernel's code for file systems could then be used to take over that VM, but not the host.
- The shell disk counts toward the VM's [mount limit](../vm/mounts.md#what-cannot-be-mounted).
