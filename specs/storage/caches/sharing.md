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
| `:profile`  | All projects that use this key, but only with the same profile           |
| `:global`   | All projects that use this key                                           |
| any other   | All projects that use the same custom key                                |

Built-in keys start with a colon so a typo fails with an error instead of silently creating a custom key.

`:repo` fits downloads, but not build folders. Build tools such as Cargo decide by modification times what is up to
date, so a session could take the build of another branch as its own, without a warning.

`:worktree` fits build folders such as `target`, because sessions in different worktrees do not replace each other's
builds. This needs more disk space. In a new worktree, such a cache starts empty. With a copy of another worktree's
builds, there would be the same danger as with `:repo`.

`:profile` fits package downloads that all projects of an account may share, while those of other accounts stay
separate, for example for work and personal projects:

```toml
[caches]
cargo-registry = { path = "~/.cargo/registry", key = ":profile" }
```

What counts is the [profile](../../configuration/profiles.md) that a session was started with, not the one that it inherits
from. Shells without a profile share a cache of their own.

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
