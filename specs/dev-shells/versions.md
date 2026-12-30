# Another version of a flake

A [dev shell](overview.md) can come from a branch, a tag, or a commit instead of the current files, for example to
use an older toolchain. The parameters after `?` have the same meaning as in Nix:

```sh
hotdesk --dev-shell '.?ref=release-1#rust' claude  # the shell 'rust' from the branch release-1
hotdesk --dev-shell '.?ref=v1.2' claude            # the usual shell from the tag v1.2
hotdesk --dev-shell '.?dir=tools#rust' claude      # from the flake in the folder tools
```

```toml
dev-shell = "~/shells?ref=v1.2&dir=tools#rust"
```

On the command line, such a value needs quotes. This page is about local flakes; for
[remote flakes](remote.md), Nix interprets the address directly.

| Parameter | Meaning                                                                                   |
| --------- | ----------------------------------------------------------------------------------------- |
| `ref`     | A branch, a tag, or a full reference such as `refs/pull/1/head`. A tag wins over a branch |
| `rev`     | The full hash of a commit. If there is a `ref` too, only `rev` counts                     |
| `dir`     | The folder of the flake, below the folder before `?`                                      |

A `ref` can also be a branch of a remote, such as `origin/main`, as it was at the last `git fetch`.

The parameters can be combined with `&`. Any other parameter is an error. Without a folder, as in
`?ref=v1.2#rust`, they refer to the project's flake.

With `ref` or `rev`, uncommitted changes do not count. The working tree stays as it is, because hotdesk reads the
files directly from the commit. A shell from a branch counts as
[changed](preparing.md#when-a-shell-is-prepared-again) if the branch moves and the files defining the shell
have changed. Branches and tags with the same shell share it. A shell from a `rev` never changes, unless somebody
tampers with the repository: Git does not check the hashes of objects when it reads them.

The last `?` separates the parameters. If the name of a folder contains a `?`, write another one after it:
`./what?` is written as `./what??`. With only one, it is an error.

## Protection of the host

An agent may have changed the repository and its Git configuration. hotdesk therefore runs no hooks, filters, or
other programs from it, and downloads nothing. It refuses commits if the Git folder belongs to another project, or
if its objects are symlinks or other special files. A commit with an unreasonable number of files or amount of
content is refused as well. A forged repository can still make Git use much memory for a short time, in the order
of 1 GB.

One gap is known: hotdesk checks this before and after it reads a commit. An agent in another session that
replaces files of the Git folder at exactly the right moments could get the files of another repository into the
VM that prepares the shell.

## Limits

- The branch, tag, or commit must exist in the local repository, with all its files. Run `git fetch` first if it is
  missing.
- `ref` and `rev` only work in a Git repository.
- A clone that borrows objects from another repository (`git clone --shared` or `--reference`) cannot be used with
  `ref` or `rev`.
- Submodules are empty folders, and files in Git LFS are only the small text files that stand for them.
