# Dev shells

Project tools come from a Nix dev shell. When a project defines one, the agent automatically gets the same
compilers, runtimes, and tools you use—no extra setup required. You can use your regular dev shell or a smaller
one tailored for agents, with nothing hotdesk-specific inside it.

## Choosing a shell

By default, hotdesk selects the `agent` dev shell from the project's flake, falling back to the `default`
shell, and finally to the plain Debian image if there is no flake or it has neither shell. You can pick a
different shell for a single session or in the [configuration](../configuration/overview.md):

```sh
hotdesk --dev-shell ci claude                  # another shell from the project's flake
hotdesk --dev-shell .#project/repo1 claude     # a shell from the flake in this folder, also with a slash
hotdesk --dev-shell ~/shells#rust claude       # a shell from an external flake
hotdesk --dev-shell github:acme/shells claude  # a shell from a remote flake
hotdesk --dev-shell none claude                # plain system without a dev shell
```

```toml
dev-shell = "~/shells#rust"
```

A value containing a slash—or equal to `.`, `..`, or `~`—is treated as a folder path; anything else is a shell
name in the project's flake. Thus `./tools` refers to a folder, while `tools` refers to a shell named `tools`.
If only a folder is given, hotdesk picks `agent`, then `default`, just as it does for a project. Relative paths
resolve from the configuration file, or from the current directory for `--dev-shell` and `HOTDESK_DEV_SHELL`.

Everything after the last `#` is the name of a shell, even if it contains a slash: `project/repo1` is a folder,
while `.#project/repo1` is a shell from the flake in the current folder. `#project/repo1` always uses the
project's flake, but needs quotes on the command line. A name always means exactly one of the flake's dev shells,
so `.#v1.2` is the shell called `v1.2`. Names with `"`, `#`, or control characters cannot be used.

A flake can also live on a remote server. A value with a colon before the first `/`, `?`, or `#`, such as
`github:acme/shells`, is treated as the address of a [remote flake](remote.md) rather than a local folder.

A shell can also come from [another version of a flake](versions.md), such as a branch, a tag, or a commit, or from
a flake in a subfolder.

A missing shell name or a broken flake is an error: hotdesk prints Nix's error output rather than silently
falling back to a plain system.

Inside a Git repository, flakes only see files tracked by Git, following standard Nix behaviour. If a project's
`flake.nix` is untracked, hotdesk warns and starts without a dev shell.

A flake cannot live directly in the home folder, nor be reached through a symlink an agent can modify (such as
one inside the project, another worktree, or any agent's state folder).

## In a session

The agent, any subprocesses it launches, and `hotdesk shell` all run inside the dev shell, with its packages,
environment variables, and shell hook. The shell hook runs in the project folder at session startup and cannot
read interactive input; if it exits the shell, the session ends too.

Environment variables set by hotdesk (such as networking and agent variables) override those from the dev
shell, except for locale and editor variables, which are left to the dev shell. User-configured
[environment variables](../host-configuration/variables.md) override both.

`nix run nixpkgs#TOOL` works inside any session—even without a dev shell—to run a one-off tool. It uses a
pinned version of nixpkgs, and the tool is discarded when the session ends.

Languages, build tools, and test runners belong in the dev shell. Tools that require system daemons, such as
Docker, belong in the [VM image](../vm/image.md) or an [extension](../extensions/overview.md).

Before its first use, a dev shell must be [prepared](preparing.md), which can take a few minutes. hotdesk then
[stores](storing.md) the result for later sessions.

## Limits

- The dev shell must support Linux on the host's CPU architecture. A flake that only defines macOS shells fails
  with an error; pass `--dev-shell none` to bypass it.
- Flakes and flake inputs requiring authentication are not supported. Authenticated binary caches are
  [planned](../extensions/nix.md#binary-caches-with-a-login).
- Without a lock file, a flake must declare URLs for its inputs (only `nixpkgs` resolves implicitly).
- Flakes cannot inspect their Git revision (`self.rev`).
- A shell hook may write files into the project that reference paths inside the VM (such as Git hooks); those
  will not work on the host.
- Background processes started by the shell hook, and files written outside the project, do not outlive the
  session.
