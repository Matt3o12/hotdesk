# Dev shells

_Milestone "Dev shells"._

A project's tools come from a Nix dev shell. It can be the user's normal shell or a
smaller one made for agents; hotdesk treats both the same. The shell does not have to be
defined in the project itself.

## Choosing the shell

The first match wins:

1. The shell named by the user, in the configuration or for one run
2. The project's own shell for agents, if its flake has one
3. The project's default shell
4. None: the plain Debian system

The user can name a shell of the project's flake, a folder with another flake, or both. `none` starts
without a dev shell, also if the project has one. A project without a flake starts as fast as before.

A relative folder starts where the user is, also if it comes from a variable. A `.envrc` therefore needs
an absolute path. In a configuration file, it starts at that file. The same rules as for other folders apply to it: a flake cannot be the home folder, or
be reached through a link that an agent can change.

If the user has named a shell that does not exist, that is an error. The same holds for a flake that
does not work: hotdesk shows Nix's error and how to start without the shell, instead of doing that by
itself.

A flake in a Git repository consists of the files that Git knows, like for Nix. If Git does not know
`flake.nix` itself, hotdesk says so and starts without the shell.

hotdesk does not interpret `.envrc` files. They can set hotdesk's environment variables.

## Preparing it

- **The shell is built inside a VM.** It has to be a Linux shell, and this way the host
  neither evaluates nor builds a flake that an agent may have changed.
- **That VM has no agent and no secrets.** It gets a read-only copy of the files that belong to the
  flake, without the Git folder, and nothing else of the project, of the user, or of the agent's state.
  Outside of Git, that is the whole folder of the flake.
- **The flake is never changed.** If its lock file is missing or incomplete, Nix chooses the versions
  while the shell is prepared, and they stay until it is prepared again.
- **It uses the [binary caches](extensions.md#nix) of the user**, but not what sessions have built.
- **Settings for Nix in the flake are accepted**, such as additional caches. They only have an effect
  on what is prepared for this project.
- **The result is kept and reused** until something that defines the shell changes: the
  flake, its lock file, or the Nix files it uses. Other changes in the project do not count,
  and finding out must be quick even in a large project. A normal start does no Nix work.
- **Changes are noticed by what Nix has read**: the content of these files and whether they are
  executable, new names in the folders that it has listed, new Nix files anywhere in the flake, and the lock file. What remains is a flake
  that only asks whether some other file exists. A shell that is built from the whole project is
  prepared again after almost every change, and hotdesk points that out.
- **The user can force it to be prepared again**, for changes that hotdesk cannot detect.
- **An interrupted or failed preparation is never reused.** Two sessions that prepare the
  same shell at once do not damage each other's result.
- **Old results are removed** if nobody has used them for a while. Of each project, only a few stay,
  because branches can need different ones. A shell can be many gigabytes.
- **An earlier shell of the same project speeds up the next one.** Only what has changed is downloaded
  or built, unless the user has forced it to be prepared again.
- **The user sees what is happening**, because the first time can take minutes.
- **No session can change a prepared shell**, and none is shared between projects, see
  [storage](storage.md).

A flake outside of the project counts as a project of its own.

## Inside the session

The agent, everything it starts, and `hotdesk shell` get the same environment.

- **All of the shell counts**: programs, variables and its start-up hook. The hook runs when the
  session starts, in the project, and cannot ask for input. A hook that ends the shell also ends the
  session, and hotdesk says so. Replacing the shell with another one (`exec zsh`) is left out.
- **What hotdesk sets wins** over variables of the shell, for example those for the network and for the
  agent. Exceptions are the language and the editor, which are up to the shell, and variables that a hook makes
  read-only.
- **The user's own variables** only get in if the [configuration](configuration.md#variables) says so. Those with
  an exact name win over the shell, also if they are switched off, and also for the language and the editor. The
  shell wins over those that only match a pattern.
- **The interactive shell is a complete one.** Dev shells often bring a minimal Bash without
  history or completion, which must not replace it.
- **Nothing waits for input by surprise.** Git uses no pager, and an editor is always set.
- **More tools are one command away.** `nix run nixpkgs#<tool>` uses a pinned nixpkgs, so it
  is quick, repeatable and does not need the global registry. Such tools last until the end
  of the session.

## What belongs in the shell

Languages, build tools and test tools, including large ones such as a browser for tests.
What needs system services or special rights, such as a container engine, cannot come from
a dev shell and belongs in the [image](vm-image.md) or an [extension](extensions.md).

## Limits

- The shell must support Linux. A shell that only works on macOS is an error, not a silent
  fallback to the plain system.
- Preparing a large shell may need more memory than a normal session. The VM for it has more, and the
  option for memory raises that further.
- A flake cannot find out which commit it belongs to (`self.rev`), because it is prepared without Git.
- Without a lock file, `nixpkgs` is the only input that a flake can name without saying where it is.
- Inputs that need credentials do not work, because the VM has none. Only binary caches can have a
  [login](networking.md#logins).
- A start-up hook can write to the project, for example Git hooks that refer to programs in the VM.
  Such files do not work on the host.
- What the hook starts in the background or stores outside of the project ends with the session.
