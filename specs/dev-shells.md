# Dev shells

*Milestone "Dev shells".*

A project's tools come from a Nix dev shell. It can be the user's normal shell or a
smaller one made for agents; hotdesk treats both the same. The shell does not have to be
defined in the project itself.

## Choosing the shell

The first match wins:

1. The shell named by the user, in the configuration or for one run
2. The project's own shell for agents, if its flake has one
3. The project's default shell
4. None: the plain Debian system

hotdesk does not interpret `.envrc` files. They can set hotdesk's environment variables.

## Preparing it

- **The shell is built inside a VM.** It has to be a Linux shell, and this way the host
  neither evaluates nor builds a flake that an agent may have changed.
- **The result is kept and reused** until something that defines the shell changes: the
  flake, its lock file, or the Nix files it uses. Other changes in the project do not count,
  and finding out must be quick even in a large project. A normal start does no Nix work.
- **The user can force it to be prepared again**, for changes that hotdesk cannot detect.
- **An interrupted or failed preparation is never reused.** Two sessions that prepare the
  same shell at once do not damage each other's result.
- **Old results are removed** once a newer one works. A shell can be many gigabytes.
- **The user sees what is happening**, because the first time can take minutes.
- **The prepared tools are read-only and shared** by all VMs, see [storage](storage.md).

If the flake is outside the project, it is made available to the preparation read-only.

## Inside the session

The agent, everything it starts, and `hotdesk shell` get the same environment.

- **All of the shell counts**: programs, variables and its start-up hook.
- **The interactive shell is a complete one.** Dev shells often bring a minimal Bash without
  history or completion, which must not replace it.
- **Nothing waits for input by surprise.** Git uses no pager, and an editor is always set.
- **More tools are one command away.** `nix run nixpkgs#<tool>` uses a pinned nixpkgs, so it
  is quick, repeatable and does not need the global registry. Such tools last until the end
  of the session.
- **The user's own variables** only get in if the configuration forwards them.

## What belongs in the shell

Languages, build tools and test tools, including large ones such as a browser for tests.
What needs system services or special rights, such as a container engine, cannot come from
a dev shell and belongs in the [image](vm-image.md) or an [extension](extensions.md).

## Limits

- The shell must support Linux. A shell that only works on macOS is an error, not a silent
  fallback to the plain system.
- Preparing a large shell may need more memory than a normal session.
