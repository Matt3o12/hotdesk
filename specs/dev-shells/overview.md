# Dev shells

The tools of a project come from a Nix dev shell. If the project has one, the agent finds the same compilers
and programs as the user, without any setup. The dev shell can be the user's normal one or a smaller one for
agents, and it needs nothing that is specific to hotdesk.

## Choosing a shell

hotdesk uses the shell named `agent` in the project's flake. If there is none, it uses the default shell, and
otherwise the plain Debian system. The user can choose another one, for a single session or in the
[configuration](../configuration/overview.md):

```sh
hotdesk --dev-shell ci claude             # another shell of the project
hotdesk --dev-shell ~/shells#rust claude  # a shell of another flake
hotdesk --dev-shell none claude           # the plain system
```

```toml
dev-shell = "~/shells#rust"
```

A folder contains a slash or is `.`, `..` or `~`: `./tools` is a folder and `tools` is a name. If only a
folder is given, hotdesk chooses between its shells as in a project. A relative folder starts at the
configuration file, or at the current folder on the command line and in the variable `HOTDESK_DEV_SHELL`.

A chosen shell that does not exist is an error, and so is a flake that does not work. hotdesk shows Nix's
message and does not silently start without the shell.

In a Git repository, a flake consists of the files that Git knows, as usual with Nix. If the project's
`flake.nix` was never added to Git, hotdesk says so and starts without a dev shell.

A flake cannot be the home folder. It also cannot be reached through a link that an agent can change, such as
one in the project, in another worktree or in the state of an agent.

## In a session

The agent, everything that it starts and `hotdesk shell` run in the dev shell, with its programs, its
variables and its start-up hook. The hook runs in the project when the session starts, and cannot ask for
input. If it ends the shell, the session ends too.

Variables that hotdesk sets win over those of the dev shell, for example for the network and the agent. Only
the language and the editor are up to the dev shell. The user's own
[variables](../host-configuration/variables.md) win over both.

`nix run nixpkgs#TOOL` runs a tool that is missing, also without a dev shell. It always uses the same version
of nixpkgs, and the tool is gone after the session.

Languages, build tools and test tools belong in the dev shell. Something that needs system services, such as
Docker, belongs in the [image](../vm/image.md) or an [extension](../extensions/overview.md).

Before the first session, a shell has to be [prepared](preparing.md), which can take minutes.

## Limits

- The shell must support Linux on the processor of the host. A flake that only has shells for macOS is an
  error, and `--dev-shell none` starts without it.
- Inputs that need a login do not work. For binary caches, this is
  [planned](../extensions/nix.md#binary-caches-with-a-login).
- Without a lock file, a flake has to say where its inputs come from. Only `nixpkgs` works without that.
- A flake cannot find out its commit (`self.rev`).
- A start-up hook can write files to the project that refer to programs in the VM, such as Git hooks. They do
  not work on the host.
- What the hook starts in the background or stores outside of the project ends with the session.
