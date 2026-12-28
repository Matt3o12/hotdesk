# Cargo

With the Cargo extension enabled, Rust projects keep their downloads and build output across sessions, so a new
session does not have to compile everything again.

```toml
[cargo]
enable = true  # default: false
```

For most projects, nothing else is needed. The Rust toolchain itself comes from the project's
[dev shell](../dev-shells/overview.md).

## What is kept

The extension adds three [caches](../storage/caches/overview.md):

| Name             | Folder              | Shared by                              |
| ---------------- | ------------------- | -------------------------------------- |
| `cargo-registry` | `~/.cargo/registry` | All worktrees of the repository        |
| `cargo-git`      | `~/.cargo/git`      | All worktrees of the repository        |
| `cargo-target`   | `target`            | Only sessions in the same Git worktree |

Each worktree has its own build output, so that agents working on different branches do not replace each other's
builds. This needs more disk space. In a new worktree, `target` starts empty, so the first build compiles
everything. The downloads are already there.

Builds on the host stay separate, because builds for Linux and macOS do not mix. If the host has no `target` folder
yet, an empty one may appear there.

Credentials, settings and installed programs in `~/.cargo` are not kept.

## Changing the defaults

If the Rust workspace is in a subfolder, name its `target` folder, relative to the root of the project:

```toml
[cargo]
enable = true
target = "backend/target"  # default: "target"
```

The three folders are ordinary caches. An entry with the same name under `[caches]` replaces one of them, and
`false` switches it off. A project with several workspaces can add a cache for each further `target` folder:

```toml
[caches]
cargo-git = false
tools-target = { path = "tools/target", key = ":worktree" }
```

An entry replaces the whole default, not only the path, so a build folder needs `key = ":worktree"` as well.
Otherwise, all worktrees of the repository share it, which [can lead to wrong builds](../storage/caches/sharing.md).

If `cargo-target` is replaced there, `target` and `copy-target` under `[cargo]` have no effect. hotdesk reports that
as an error if both are in the same file.

## Starting with a copy

In large projects, a full `target` folder for each worktree can be too much. New worktrees can start with a copy of
the one that another worktree of the repository saved last:

```toml
[cargo]
enable = true
copy-target = true  # default: false
```

The first build is faster, and the copy needs little extra space until files change, if the host's file system can
clone files, as on macOS.

This is off by default because it can lead to wrong builds. Cargo decides by modification times what to compile
again. If the files of the new worktree are older than the copied build, Cargo takes the build of the other branch as
up to date, without a warning. To be sure, run `cargo clean -p NAME` in the new worktree for each of the project's
own crates. The builds of its dependencies stay.

Only `target` is copied, and none of the other caches of the worktree. Changing the setting counts as a new cache, so
no worktree goes on with the `target` that it had. The old one stays on the host until you
[delete](../storage/cleanup.md) everything that is stored for the project. A worktree that already has saved caches
with the key `:worktree` starts with an empty `target` instead of a copy.

## Limits

- If a project moves Cargo's home or its build output to other folders, the caches have to be changed to match.
- If `target` contains files of the project itself, the cache hides them in the VM. Switch it off with
  `cargo-target = false` under `[caches]`.
- Two sessions in the same worktree do not share new builds while they run, and the last one to end
  [wins](../storage/caches/saving.md).

## Later

- Downloads from private registries, with the login kept [out of the VM](../networking/secrets.md)
- A compiler cache on the host that all VMs share
