# Caches

A cache is a folder in the VM that is kept for later sessions, such as downloads or build output. Without one,
every session starts from scratch.

```toml
[caches]
cargo-registry = "~/.cargo/registry"
build = "target"
```

Each cache has a name and a path in the VM. The path is in the home folder or in the project, and a relative
one starts at the project. The host does not see the files in a cache.

A cache in the project hides the host's folder at that place, so build output for Linux and macOS stays apart.
If the host has no such folder, an empty one may appear there.

A cache in the [global file](../../configuration/overview.md#global-file) applies to every project, but each
project still has its own. How sessions use a cache at the same time is described in [saving](saving.md), and
how projects share one in [sharing](sharing.md).

## Limits

hotdesk refuses paths that would hide something important, such as the project itself, its Git data or the
agent's state. A cache also cannot overlap with another cache or a mounted folder, except for the project, and
cannot replace a file or a link.

A cache should not contain logins or settings. The example therefore names only the downloads of Cargo and not
its whole folder.

Programs can empty the folder of a cache, but not delete or rename it. `cargo clean` deletes everything in
`target` and then reports an error, which is harmless.

The agent is told which folders are caches, and which of them other projects share.

## Mounted folder or cache?

|                      | Mounted folder                    | Cache                              |
| -------------------- | --------------------------------- | ---------------------------------- |
| **Use it for**       | Files that the host needs as well | Files that a tool can create again |
| **Several sessions** | See each other's changes at once  | Do not see each other's changes    |
| **If deleted**       | The user's data is lost           | The next session is slower         |

Do not mount the host's own `~/.cache` instead. Files for macOS and Linux would mix there, and the locks of
tools such as Cargo may not work between VMs.

## Later

- A folder that several sessions write to at once. It would only suit tools that need no locks and never
  change a finished file.
- A service on the host that several VMs can ask, such as a compiler cache or a mirror for packages. Where a
  tool supports it, this is probably better than such a folder.
- Size limits that the user can choose, and deleting caches that were not used for a long time.
- Saving a cache during a long session.
