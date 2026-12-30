# Remote flakes

A [dev shell](overview.md) can come from a remote flake hosted on a server—for example, a shared toolchain
repository maintained by a team:

```sh
hotdesk --dev-shell 'github:acme/shells#rust' claude          # the shell 'rust' from the default branch
hotdesk --dev-shell 'github:acme/shells?ref=v2#rust' claude   # from the branch or tag v2
```

```toml
dev-shell = "github:acme/shells?ref=v2#rust"
```

Quote remote addresses on the command line so your shell does not interpret `?` or `#`. If you omit `#NAME`,
hotdesk selects `agent`, then `default`, just as with local flakes.

hotdesk does not parse the flake address itself; it passes it directly to Nix inside the
[preparation VM](preparing.md). Any remote syntax Nix supports works, such as `gitlab:owner/repo` or
`git+https://example.org/shells.git`. Query parameters after `?` are likewise Nix's own parameters, not
hotdesk's [local flake parameters](versions.md).

hotdesk treats a value as a remote flake address when a colon appears before the first `/`, `?`, or `#`.
To refer to a local folder or shell name containing a colon, write `./a:b` or `#a:b`.

## Updates

Once hotdesk prepares a remote flake, it pins the resolved commit and keeps using it. A session never changes
unexpectedly just because someone pushed to the remote repository: hotdesk never checks for updates
automatically (regardless of [`dev-shell-refresh`](refreshing.md)) and does not notify you when newer commits
exist. `hotdesk update` only updates the [system of the VMs and the agents](../updates.md#updating-now), not dev
shells. The shell only updates when:

- You start a session with `--refresh-dev-shell`, which resolves the latest commit for the branch or tag.
- You change the flake address, such as switching to a different `ref`.

hotdesk prints the resolved commit whenever it prepares the shell, and `hotdesk config` shows the pinned
commit at any time. The date is that of the commit:

```
$ hotdesk --refresh-dev-shell claude
hotdesk: the dev shell github:acme/shells?ref=v2#rust now comes from commit 4f1c2a9e07b3 (3 December 2026). Before, it was commit 81d07be5c264 (12 October 2026)
```

If the shell needs to be prepared again for any other reason—such as a new [storage format](storing.md), or
after expiring from disuse—hotdesk rebuilds from the same pinned commit. If that commit is no longer available
on the server, startup fails; pass `--refresh-dev-shell` to move to the latest commit. Only
`hotdesk storage delete` clears the pinned commit, so `hotdesk storage` lists a remote flake even if none of its
shells is left.

Addresses that do not point to a Git repository (such as tarball URLs) have no commit; hotdesk pins and shows
their content hash instead.

## Who shares a shell

Every project using the exact same address shares both its prepared shells and its pinned commit, so
refreshing the shell in one project updates it for all of them. The other shells of the same address follow
when they are next used. Two addresses written differently are tracked separately even if they resolve to the
same flake.

The project that needs a shell first prepares it with its own binary caches, and the others then
[use the result](preparing.md#who-shares-a-shell).

In [`hotdesk storage`](../storage/cleanup.md#the-list), each remote address appears on its own line. Use the
address in place of a folder path, without a shell name, to delete all of its shells:

```sh
hotdesk storage delete --project 'github:acme/shells?ref=v2'
```

A remote flake has no folder that could be missing, so `hotdesk storage cleanup` only looks at when its shells
were last used. It never deletes the pinned commit.

## Where the commit is stored

Each remote address gets a folder alongside project folders in `~/.cache/hotdesk/dev-shells`, named with the
SHA3-256 hash of the address (excluding `#` and the shell name). It contains the
[usual files](storing.md#where-shells-are-stored), except that a file `address` with the address replaces
`project`. The pinned commit is in `source.json`, and in the `origin` of each shell's `info.json`. For
`github:acme/shells`, that file is
`~/.cache/hotdesk/dev-shells/v2-8f37ea9eb6ee6c027660c2ddd080bfda0ce956936c1f0071a8046fd2a67bf083/source.json`:

```json
{
  "resolved": "github:acme/shells/4f1c2a9e07b3d5568f0ae2c91b74d3806e5fa912",
  "commit": "4f1c2a9e07b3d5568f0ae2c91b74d3806e5fa912",
  "date": "2026-12-03T09:12:44Z"
}
```

`resolved` is the locked reference Nix returned, which hotdesk passes back to Nix whenever it rebuilds the
shell. `commit` is the content hash if the address does not point to a Git repository, and `date` is `null` if
the server does not send one. A new storage format takes this file over.

## Safety

Whoever controls the remote flake controls what runs inside your session. Its packages and shell hook run
alongside the agent, with full access to your project, the agent's login, and anything else the VM can reach.
Only use remote flakes from people you trust as much as the authors of your own project.

- If you point to a branch or tag, the repository owner can change what the next `--refresh-dev-shell` pulls
  in. To prevent that, pin a specific commit in the address, such as
  `github:acme/shells/4f1c2a9e07b3d5568f0ae2c91b74d3806e5fa912`.
- A refresh [reuses packages](preparing.md#packages-from-earlier-shells) from earlier shells of the same
  address, including those from a bad commit. If the remote flake was compromised, refreshing to a good commit is
  therefore not enough. Run `hotdesk storage delete --project ADDRESS`, which deletes its shells and also clears
  the pinned commit.
- The host never downloads or evaluates the flake. Only the VM that prepares the shell does, and it
  [gets nothing](preparing.md#protection-of-the-host) from your project, from earlier sessions, or from you.
- hotdesk rejects local-filesystem addresses such as `path:/etc` or `git+file:///srv/shells`, because Nix
  would resolve them inside the VM rather than on the host. Use a
  [local folder path](overview.md#choosing-a-shell) for flakes on the host.

## Limits

- Authenticated remotes are not supported: private repositories and `git+ssh` addresses do not work. Clone the
  repository locally and point to its folder instead.
- The commit only pins the inputs of a flake that has a lock file. Without one, they can be newer whenever the
  shell is prepared again.
- Remote flakes do not belong to any [project group](../configuration/project-groups.md), so every profile can
  use them.
- Internet access is required on the first run and whenever you refresh, but not for subsequent starts, unless
  the shell has to be prepared again.
