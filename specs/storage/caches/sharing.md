# Sharing caches

By default, all worktrees of a repository share a cache while other projects stay isolated. Setting `key`
controls how a cache is scoped:

```toml
[caches]
cargo-registry = "~/.cargo/registry"                 # shorthand defaults to key = ":repo"
build = { path = "target", key = ":worktree" }
npm = { path = "~/.npm", key = ":global" }
models = { path = "~/.cache/models", key = "ml" }    # custom shared key
```

| Key         | Shared by                                                                |
| ----------- | ------------------------------------------------------------------------ |
| `:repo`     | All worktrees of a repository, or a single project without Git (default) |
| `:worktree` | Only sessions in the same worktree (equivalent to `:repo` without Git)   |
| `:global`   | All projects that use this key                                           |
| any other   | All projects that use the same custom key                                |

Built-in keys start with a colon so a typo fails with an error instead of silently creating a custom key.

`:worktree` fits build directories like `target`: sessions in different worktrees avoid overwriting each
other's builds at the cost of extra disk space. A brand-new worktree is seeded from whichever worktree in the
repository saved most recently.

`:global` fits immutable package downloads that are identical across projects. Note that any projects sharing a
key can read and modify each other's cached files, even across different
[project groups](../../configuration/project-groups.md).

A cache is identified by its key and name. Two projects sharing a cache must use the same name, though they may
mount it at different paths. Changing a cache's key starts a fresh empty cache; data under the old key remains
until you [delete](../cleanup.md) it.

## Caches with the same key

Caches sharing a key are saved together so their states stay consistent. When a session changes one of them,
the caches it does not use are also reset to how they were when the session started. If two projects with
different caches share a key and run at the same time, one can therefore undo what the other saved.

Caches with different keys are saved independently; a failure saving one does not affect the others.
