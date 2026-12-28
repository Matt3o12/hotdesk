# Names of stored data

hotdesk stores data for projects, repositories and worktrees on the host, such as [caches](caches/overview.md), prepared
[dev shells](../dev-shells/preparing.md) and [your answers](../configuration/project-files.md#how-answers-are-stored). It
finds them by a name that it can work out from the path:

```
v1-HASH
```

- **`HASH`** is the SHA3-256 of what the data belongs to, usually a full path without symlinks. A path itself would not be
  a safe name, because it contains slashes and can be too long.
- **`v1`** is the version of the name and of the format together. If either changes, the number changes, so hotdesk never
  takes old data for something else.

The hash protects nothing by itself, because everybody who knows the path can work it out. The full path is therefore
stored with the data as well, and has to match. If it does not, or if the version is unknown, hotdesk treats the data as
missing.

New answers replace those of older versions, so that an old permission cannot come back. Other data of older versions stays
until you [delete](cleanup.md) it.

Downloads of agents are different: their publishers decide which hash proves that a download is genuine.
