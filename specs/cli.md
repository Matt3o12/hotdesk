# Command line

```
hotdesk [OPTIONS] PROFILE [AGENT ARGUMENTS...]
hotdesk [OPTIONS] COMMAND
```

`hotdesk --help` and `hotdesk COMMAND --help` list all details. This spec says what the commands promise, and why.

## Starting an agent

`hotdesk claude` starts the [profile](configuration.md#profiles) named `claude`. Which names exist depends on the
user's configuration: someone with two accounts may have `claude-work` and `claude-private`, and no plain `claude`.

- **Options for hotdesk come before the profile.** Everything after it goes to the agent unchanged, so
  `hotdesk --memory 8G claude --resume` needs no separator.
- **The project is the Git worktree** that contains the current folder, or the current folder outside of Git. A
  repository that contains the user's whole home folder does not count.
- **An unknown or disabled name is an error** that lists the available profiles.
- **Profiles and commands share one namespace.** A profile cannot have the name of a command.

**The exit status is the agent's.** If hotdesk itself fails, it says so and returns 1, or 2 if it does not understand the
command line. A signal during the start, such as Ctrl-C, ends it after it has cleaned up. How to leave the end of a
session early is described in [vm-runtime](vm-runtime.md#the-end-of-a-session).

## Commands

| Command    | Purpose                                                                                                   |
| ---------- | --------------------------------------------------------------------------------------------------------- |
| `shell`    | Open a plain shell in the VM an agent would get                                                           |
| `list`     | List running sessions                                                                                     |
| `forward`  | Make a port of a running session available on the host, see [networking](networking.md#ports-on-the-host) |
| `config`   | Print the final configuration and where each value came from, see [configuration](configuration.md#rules) |
| `cache`    | Show and delete what is kept for projects                                                                 |
| `projects` | Show and change which group a project belongs to                                                          |
| `doctor`   | Check the computer and the configuration, without a VM                                                    |

Everything after `shell` goes to the shell unchanged, so `hotdesk shell -c 'make test'` runs a single command.

### Caches

`hotdesk cache` looks after everything that is kept for projects: their [caches](storage.md),
[Docker images](storage.md#docker-images) and [Nix builds](storage.md#nix-builds). Prepared dev shells are not included.

- **`hotdesk cache list`**, or `hotdesk cache` alone, shows the space that each one takes, and which projects and
  worktrees no longer exist.
- **`hotdesk cache delete`** deletes everything kept for the current project and its worktrees, or for the project in a
  given folder, which does not have to exist any more. For a worktree that is gone, it only deletes what belonged to that
  worktree, because nothing leads from there to the project.
- **Caches that several projects share are never deleted with a project.** `hotdesk cache delete --key :global` deletes
  those with this [key](configuration.md#who-shares-a-cache).
- **`hotdesk cache cleanup`** deletes what belongs to projects and worktrees that no longer exist. That includes those on
  a disk that is not connected, so it needs either `--dry`, which only shows them, or `--force`.
- **Sessions that still run are not disturbed**, and do not bring back a deleted cache or Docker images when they end.
  What Nix builds in them is still kept.

### Project groups

`hotdesk projects list`, or `hotdesk projects` alone, lists folders with their
[group](configuration.md#project-groups) and where it comes from: the configuration, or an answer of the user. It also
shows which folders of the configuration are missing, and which answers have no effect.

- **`hotdesk projects set GROUP`** and **`hotdesk projects forget`** change the answer for the current project, or for the
  one in a given folder. They cannot change what the configuration assigns.
- **`hotdesk projects cleanup`** removes the answers for folders that no longer exist. Like for caches, it needs `--dry` or
  `--force`.

### Running sessions

`hotdesk list` shows the sessions that run: name, project, profile or `shell`, since when, their
[ports](networking.md#ports-on-the-host), and where a [browser](networking.md#names-in-the-browser) finds them.

- **Every session has a name.** It comes from the folder of the project. If a running session already has it, a number is
  added, such as `fix-login-2`, also for a second session in the same project. A session keeps its name until it ends.
- **`--name` chooses one** at the start. It is an error if another session has it.
- **Names consist of lowercase letters, digits and hyphens**, because they become
  [names in the browser](networking.md#names-in-the-browser). The name of a folder is converted.
- **It never shows the arguments of a command.** They can contain prompts or secrets.
- **It only shows sessions**: neither those that have crashed, which `hotdesk doctor` finds, nor the VM that prepares a dev
  shell. It mentions what it cannot read, and shows the rest.

### Doctor

`hotdesk doctor` does the checks of a start without starting anything, and shows all results together. A start ends
with the first problem.

- **It covers a session in the current folder**, with every profile that is enabled: whether the computer can run VMs,
  the files with settings, everything that they name, and whether an agent could change them. Options and variables
  have the same effect as for a session.
- **It changes nothing, asks nothing, and shows no secrets.**
- **What would stop a session is a problem**, and what a session only mentions or ignores is a warning. Only problems
  make the command fail. Everything else is a hint.
- **What the user wants that way is no problem**, such as a profile that is not allowed in the current folder. Neither is
  a computer without [KVM in the VM](extensions.md#kvm) or [Rosetta](extensions.md#rosetta), unless the configuration
  requires it.
- **It also works outside of a project**, for example in the home folder, where no session starts. It says so, and checks
  everything that does not depend on a project.

It also looks at what a start does not check:

- **What makes a session useless although it starts:** too little disk space, and a server for the agent's API that cannot
  be reached. These are warnings, because both can change at any time, for example on a train or without a VPN. It only
  connects to the server that the profile uses, and sends nothing. Servers of cloud providers are not checked.
- **Whether each profile has a login**, but not whether it still works. None is no mistake, because the user can log in
  inside the VM. It never looks into the macOS Keychain, which could ask for permission and does not help in a VM.
- **What can be cleaned up:** caches and answers for projects that no longer exist, with the command for it, and what is
  left of sessions that have crashed. The next start removes the latter by itself. It is a warning if a VM still
  runs without its hotdesk, because it uses memory, or if the operating system
  [cannot end it](vm-runtime.md#the-end-of-a-session).
- **Running sessions that need attention:** those that do not answer, and those that the [list](#running-sessions) cannot
  show.
- **Ports:** which ones in the configuration are taken, by whom, and what the next session would get instead. It warns about
  [names](networking.md#names-in-the-browser) that do not lead to their session, and says which address works.

**It cannot find everything.** What only shows up while the VM or the dev shell is prepared is still found at a start.
Some mistakes also hide others, for example if a file cannot be understood. What is shown is right, even if it is not
everything.

`hotdesk doctor --config FILE` only checks what is in this file, as a [global file](configuration.md#global-file). A
project's file can be checked in the same way. The result does not depend on the computer, the environment or the
current folder, and it does not matter whether something that the file names exists. A configuration can therefore be
checked where it is built, also for another computer. It only finds what is wrong on every computer.

## Options

```sh
hotdesk --memory 8G --cpus 6 claude
hotdesk --add-dir ~/other-project --add-dir ~/notes:ro claude
hotdesk --dev-shell ~/shells#rust shell
```

- **`--memory` and `--cpus`** set the size of the VM.
- **`--add-dir FOLDER`** makes another folder available and can be repeated. `:ro` at the end makes it read-only. If the
  same folder is added both ways, it is writable.
- **`--dev-shell`** takes the name of a shell in the project's flake, a folder, or `FOLDER#NAME`. A folder contains a
  slash or is `.`, `..` or `~`, so `./tools` is a folder and `tools` a name. `none` means the plain system.
- **`--refresh-dev-shell`** prepares the [dev shell](dev-shells.md) again.
- **`--kvm`, `--rosetta` and `--docker`** switch on an [extension](extensions.md#what-one-may-do) for this session only.
- **`--name`** chooses the [name of the session](#running-sessions), and **`--profile`** the
  [profile of a shell](#shells-and-profiles).

Some options also have an [environment variable](configuration.md#sources), such as `HOTDESK_DEV_SHELL`.
The option wins.

## Shells and profiles

`hotdesk --profile NAME shell` opens the shell in the environment of a profile, with its login and variables. The same
limits apply as for the agent. With `config`, the option shows the settings of the profile. Everything else refuses it.

**Without it, a shell gets no login, no state and no variables of any agent**, so nobody uses the wrong account by
accident. This also holds for variables that a file sets by their name, and hotdesk says which ones it leaves out.
The user can still log in by hand there.

## Completion

Completion for bash, fish and zsh is part of the package. It covers commands, options, and the names that exist:
enabled profiles, project groups, running sessions, and the keys of shared caches.

The shell asks hotdesk each time, so a new profile is there at once. If the configuration has a mistake, only the
names in it are missing.
