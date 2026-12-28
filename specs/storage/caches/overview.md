# Caches

A cache is a folder inside the VM that persists across sessions—ideal for package registries and build output.
Without caches, every session starts from a cold build.

```toml
[caches]
cargo-registry = "~/.cargo/registry"
build = { path = "target", key = ":worktree" }
```

Each cache has a name and a VM path, either under the home folder or inside the project (relative paths resolve
from the project root). Cache files are stored on the host in VM storage and are not directly visible as host
files.

A cache inside the project shadows the host folder at that path, keeping Linux VM build output separate from
macOS host build output. If the host does not have that folder yet, an empty directory may be created there as
a mount point.

Caches defined in the [global config](../../configuration/overview.md#global-file) apply to every project, with
each project getting its own isolated copy by default. See [saving](saving.md) for how concurrent sessions
update a cache, and [sharing](sharing.md) for sharing caches across projects.

## Limits

hotdesk rejects cache paths that would shadow critical locations such as the project root, its Git metadata, or
the agent's state folder. A cache also cannot overlap with another cache or a mounted folder (other than the
project itself), and cannot replace a regular file or symlink.

Avoid caching folders that hold credentials or settings—that is why the example above caches only
`~/.cargo/registry` rather than all of `~/.cargo`.

Programs inside the VM can empty a cache folder, but cannot delete or rename the mount point itself. Tools like
`cargo clean` delete everything inside `target` and then emit a harmless error when trying to remove `target`
itself.

The agent is told which folders are caches and which of them are shared with other projects.

## Mounted folder or cache?

|                         | Mounted folder                | Cache                                   |
| ----------------------- | ----------------------------- | --------------------------------------- |
| **Use for**             | Files the host also needs     | Regenerable downloads and build outputs |
| **Concurrent sessions** | See each other's changes live | Isolated from each other                |
| **If deleted**          | User data is lost             | Next session is slower                  |

Do not mount the host's `~/.cache` directly. macOS and Linux artifacts would collide, and file locks used by
tools such as Cargo may not work reliably across VMs.

## Later

- Shared writable cache folders for concurrent sessions (only suitable for lock-free, content-addressed tools)
- Host-side caching services shared across VMs, such as a compiler cache or package mirror
- Configurable size limits and automatic expiry of unused caches
- Periodic checkpointing of caches during long-running sessions
