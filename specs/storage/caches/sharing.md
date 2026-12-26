# Sharing caches

All worktrees of a repository share a cache, and other projects do not see it. A key changes who shares it:

```toml
[caches]
cargo-registry = "~/.cargo/registry"                 # the short form means ":repo"
build = { path = "target", key = ":worktree" }
npm = { path = "~/.npm", key = ":global" }
models = { path = "~/.cache/models", key = "work" }  # a key of one's own
```

| Key         | Who shares the cache                                                       |
| ----------- | -------------------------------------------------------------------------- |
| `:repo`     | All worktrees of a repository, or one project without Git. The default     |
| `:worktree` | Only sessions in the same worktree. Without Git, it is the same as `:repo` |
| `:global`   | All projects that set this key                                             |
| any other   | All projects that set the same key                                         |

The built-in keys start with a colon, so that a typing mistake is an error and not a new key.

`:worktree` suits build output. Sessions in different worktrees then do not replace each other's work, but the
cache needs more space. A new worktree starts with a copy of what was saved last in any worktree of the
repository.

`:global` suits downloads, which are the same for all projects. Projects that share a key can read and change
what the others have put into the cache, also if they belong to different
[project groups](../../configuration/project-groups.md).

A cache is identified by its key and its name. Two projects that share one need the same name for it, but can
use different paths. With a new key, a cache starts empty, and what was saved under the old one stays until
the user [deletes](../cleanup.md) it.

## Caches with the same key

Caches with the same key are saved together, so that they always fit each other. If a session changes one of
them, this includes those that it does not use: they go back to how they were when the session started. If
projects with different caches share a key and run at the same time, one can therefore undo what the other has
saved.

Caches with different keys are saved independently. If saving one fails, the others are not affected.
