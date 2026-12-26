# Dev shells

A project's tools come from a Nix dev shell. It can be the user's normal shell or a smaller one made for agents; hotdesk
treats both the same. The shell does not have to be defined in the project itself.

## Choosing the shell

The first match wins:

1. The shell named by the user, in the [configuration](configuration.md) or for one run
2. The shell called `agent` in the project's flake
3. The project's default shell
4. None: the plain Debian system

```sh
hotdesk --dev-shell ci claude             # another shell of the project
hotdesk --dev-shell ~/shells#rust claude  # a shell of another flake
hotdesk --dev-shell none claude           # the plain system
```

- **If only a folder is named**, the shell called `agent` or the default one of its flake is used.
- **A relative folder starts at the configuration file** that names it, and otherwise where the user is. A variable in an
  `.envrc` therefore needs an absolute path. hotdesk does not interpret `.envrc` files itself.
- **The same rules as for other folders apply**: a flake cannot be the home folder, or be reached through a link that an agent
  can change.
- **A shell that the user has named has to exist.** Otherwise, it is an error.
- **A flake that does not work is an error**, too, also if it only has shells for other systems, such as macOS. hotdesk shows
  Nix's message and how to start without the shell, instead of doing that by itself.
- **In a Git repository, a flake consists of the files that Git knows**, like for Nix. If Git does not know the project's
  `flake.nix` itself, hotdesk says so and starts without the shell.

## Preparing it

A shell is prepared before the first session that needs it. This can take minutes, so the user sees what is happening. Later
sessions reuse the result and start without any work for Nix.

- **The shell is built inside a VM of its own.** It has to be a Linux shell, and this way the host neither evaluates nor
  builds a flake that an agent may have changed.
- **That VM has no agent and no secrets of the user.** It gets a read-only copy of the flake: all files of the repository that
  Git knows, but not the Git folder. Outside of Git, it is the whole folder of the flake. It gets nothing else of the project,
  and no mounts, files, variables or [caches](storage.md) from the configuration.
- **It uses the [binary caches](extensions.md#nix) of the user and an earlier shell of the same project**, so that only what has
  changed is downloaded or built. It gets nothing that a [session has stored](storage.md#who-can-change-what), and no
  other extensions.
- **The flake is never changed.** If its lock file is missing or incomplete, Nix chooses the versions while the shell is
  prepared, and they stay until it is prepared again.
- **Settings for Nix in the flake are accepted**, such as additional caches. They only have an effect on what is prepared for
  this project.
- **An interrupted or failed preparation is never reused.** If two sessions need the same shell at once, one waits for the
  other.

### When it is prepared again

- **Only what defines the shell counts**: the files that Nix has read for it, the lock file, and new files that Nix could find.
  Finding out is quick even in a large project. An update of hotdesk can also make it necessary.
- **hotdesk cannot notice everything**, for example if a flake only asks whether some file exists. `--refresh-dev-shell`
  prepares the shell again, without using an earlier one.
- **A shell that is built from the whole project is prepared again after almost every change.** hotdesk points that out.

### Who shares it

- **No session can change a prepared shell**, see [storage](storage.md).
- **All worktrees of a repository share the shells of its flake**, and other projects do not get them. A flake outside of the
  project counts as a project of its own, so everyone who names it shares its shells.
- **Old results are removed** if nobody has used them for a while, because a shell can be many gigabytes. Of each project, only
  a few stay, as branches can need different ones.

## Inside the session

The agent, everything it starts, and `hotdesk shell` get the same environment.

- **All of the shell counts**: programs, variables and its start-up hook. The hook runs when the session starts, in the
  project, and cannot ask for input. A hook that ends the shell also ends the session, and hotdesk says so. Replacing the shell
  with another one (`exec zsh`) is left out.
- **What hotdesk sets wins** over variables of the shell, for example those for the network and for the agent. The shell decides
  about what a project may know better, such as the language and the editor. A variable that the hook makes read-only also stays.
- **The user's own variables** have their [own priorities](configuration.md#variables).
- **The interactive shell is a complete one.** Dev shells often bring a minimal Bash without history or completion, which must
  not replace it.
- **More tools are one command away**, also without a dev shell. `nix run nixpkgs#<tool>` always uses the same version of
  nixpkgs, so it is quick and repeatable. Such tools last until the end of the session.

## What belongs in the shell

Languages, build tools and test tools, including large ones such as a browser for tests. What needs system services or special
rights, such as a container engine, belongs in the [image](vm-image.md) or an [extension](extensions.md).

## Limits

- The shell must support Linux on the processor of the host.
- Preparing a large shell may need more memory than a session. The VM for it has more, and the setting for memory can raise that.
- A flake cannot find out which commit it belongs to (`self.rev`), because it is prepared without Git.
- Without a lock file, `nixpkgs` is the only input that a flake can name without saying where it is.
- Inputs and binary caches that need a login do not work, because the VM has none. For binary caches, this is
  [planned](extensions.md#logins-for-binary-caches).
- A start-up hook can write to the project, for example Git hooks that refer to programs in the VM. Such files do not work on
  the host.
- What the hook starts in the background or stores outside of the project ends with the session.
