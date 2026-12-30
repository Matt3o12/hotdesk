# Refreshing a dev shell

By default, hotdesk [re-prepares](preparing.md) a dev shell automatically whenever the files defining it
change, and the session waits for the build to finish. If your shell takes a long time to build, you can keep
working with the previous shell and choose when to rebuild it:

```toml
dev-shell-refresh = "manual"
```

| `dev-shell-refresh` | When the shell changes                                     |
| ------------------- | ---------------------------------------------------------- |
| `"auto"`            | hotdesk rebuilds it before starting the session            |
| `"manual"`          | hotdesk warns and starts the session with an earlier shell |

This setting applies only to local flakes on the host. [Remote flakes](remote.md#updates) are never updated
automatically, regardless of `dev-shell-refresh`.

The default is `"auto"`. You can set it in any [configuration file](../configuration/overview.md).

## Refreshing manually

Pass `--refresh-dev-shell` to update the shell before starting the session. It works with both `"auto"` and
`"manual"`:

```sh
hotdesk --refresh-dev-shell claude            # update the shell, then start Claude Code
hotdesk --refresh-dev-shell shell -c true     # update the shell without starting an agent
```

The second form is handy to run in a separate terminal: with `"manual"`, you can keep starting sessions on the
old shell while the new one builds.

`--refresh-dev-shell` is also useful when a shell depends on something hotdesk
[cannot detect automatically](preparing.md#when-a-shell-is-prepared-again), or when an unlocked flake needs
newer input versions.

During a refresh, Nix re-evaluates the flake while reusing any unchanged packages from the previous shell. If
the refresh fails, no session starts and the previous shell remains intact—so with `"manual"`, running the same
command without `--refresh-dev-shell` still works.

## Rebuilding from scratch

Because a refresh reuses unchanged packages, it is not enough if a stored package is broken or you no longer
trust the previous shell, for example because an agent
[may have forged a package](preparing.md#packages-from-earlier-shells). In that case,
[delete the project's stored shells](../storage/cleanup.md#deleting):

```sh
hotdesk storage delete --only dev-shells
```

For the shell of an [external flake](overview.md), add `--project` with the folder of that flake, and for a
[remote flake](remote.md#who-shares-a-shell) with its address. If a session is preparing a shell of that flake at
this moment, its shells stay and hotdesk says so. If nothing else was deleted either, the command fails, so try it
again afterwards. Running sessions are not affected. The next session then builds or downloads everything from
scratch.

## Using an earlier shell

With `"manual"`, hotdesk first looks for a stored shell matching the current flake files exactly. If none
exists, it falls back to the most recently used shell for the same flake, shell name, and
[`ref`](versions.md), and warns you where it came from:

```
hotdesk: the dev shell has changed. This session uses the one that was prepared 17 days ago in ~/code/shop/feature1. The same command with --refresh-dev-shell updates it
```

As shown above, the fallback shell may have been prepared in another worktree of the same repository. Shells
are never mixed by name: asking for `ci` will never fall back to `agent`.

Even with `"manual"`, hotdesk still prepares a shell when no usable version exists—for example, on the first
run, if the flake had no dev shell before, or when stored shells are
[incompatible](preparing.md#when-a-shell-is-prepared-again) with the current hotdesk version. A shell pinned to
a `rev` never falls back to another version, since a commit cannot change.

## Limits

- An outdated shell may be missing a tool the project now expects, or provide a different version of it; the
  startup warning is the only indication.
- With `"auto"`, other sessions that need the same updated shell wait while it is being prepared.
