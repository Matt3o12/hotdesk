# Command line

```
hotdesk [OPTIONS] PROFILE [AGENT ARGUMENTS...]
hotdesk [OPTIONS] COMMAND
```

This is the finished command line. Its parts arrive with the milestones they belong to.

## Starting an agent

`hotdesk claude` starts the profile named `claude`. A profile is an agent together with its
settings, see [configuration](configuration.md). Which names exist depends on the user's
configuration. Someone with one account may only have `claude`, while someone else has
`claude-work` and `claude-private` and no plain `claude`.

- **Options for hotdesk come before the profile.** Everything after it goes to the agent
  unchanged, so `hotdesk --memory 8G claude --resume` needs no separator.
- **The project is the Git worktree** that contains the current folder, or the current
  folder outside of Git. A repository that contains the user's whole home folder does not count.
- The exit status is the agent's. If hotdesk itself fails, it says so and returns 1. If a signal
  such as Ctrl-C during the start ends it, it cleans up first. How to leave the end of a session early is described in
  [vm-runtime](vm-runtime.md#the-end-of-a-session).
- An unknown or disabled name is an error that lists the available profiles.

## Commands

| Command    | Purpose                                                      | Milestone       |
| ---------- | ------------------------------------------------------------ | --------------- |
| `shell`    | Open a plain shell in the VM an agent would get              | First VM        |
| `config`   | Print the final configuration and where each value came from | Configuration   |
| `list`     | List running sessions                                        | Port forwarding |
| `forward`  | Make a port of a running session available on the host       | Port forwarding |
| `cache`    | Show and delete caches                                       | Simple cache    |
| `projects` | Show and change which group a project belongs to             | Profiles        |
| `doctor`   | Check the computer and the configuration, without a VM       | Configuration   |

Everything after `shell` goes to the shell unchanged, so `hotdesk shell -c 'make test'` runs a
single command.

`hotdesk cache` lists the projects that have caches and the space they take. `hotdesk cache delete` deletes those
of the current project, or of the one in a given folder, which does not have to exist any more. Prepared dev
shells are not included.

_Milestone "Nix builds"_ adds [what Nix has built](storage.md#nix-builds) to all of these commands. It belongs to the
project, so `hotdesk cache delete` deletes it as well. Sessions that still run can add to it again.

_Milestone "Containers"_ adds the [Docker images](storage.md#docker-images) of projects to all of these commands, on a line
of their own. They belong to the project too.

_Milestone "Better caches"_ adds the [keys](configuration.md#who-shares-a-cache):

- `hotdesk cache list` shows all caches with the space they take: those with a common key, those of projects, and
  those of single worktrees. It says which projects and worktrees no longer exist. `hotdesk cache` alone does the same.
- `hotdesk cache delete` includes the caches of the project's worktrees, but never those with a common key.
  `hotdesk cache delete --key KEY` deletes these, for example with `:global`. If the given folder was a worktree
  and is none any more, only the caches of this worktree are deleted, because nothing leads from there to the project.
- `hotdesk cache cleanup` deletes the caches of projects and worktrees that no longer exist, and shows them. That
  includes those on a disk that is not connected. It needs either `--dry`, which only shows them, or `--force`.
  It says for each one whether the project or only the worktree is missing, and whether Git still knows the worktree.
  This also shows which ones the end of the next session [would delete by itself](storage.md#better-caches), and which it
  would keep.

`hotdesk projects list`, or `hotdesk projects` alone, lists folders with their [group](configuration.md#project-groups) and where it comes from: the
configuration, or an answer of the user. It also shows which folders of the configuration are missing, and which answers
have no effect because the configuration assigns the folder.

- `hotdesk projects set GROUP` and `hotdesk projects forget` change the answer for the current project, or for the
  one in a given folder. For a folder that the configuration assigns, they are an error, but an answer without effect
  can be forgotten.
- `hotdesk projects cleanup` removes the answers for folders that no longer exist, and shows them. That includes folders on
  a disk that is not connected. It needs either `--dry`, which only shows them, or `--force`.

### Running sessions

_Milestone "Port forwarding"._ `hotdesk list` shows the sessions that run: name, project, profile or `shell`, since when,
their [ports](networking.md#ports-on-the-host), and where a [browser](networking.md#names-in-the-browser) finds them.

- **Every session has a name.** It comes from the folder of the project. If a running session already has it, a number is
  added, such as `fix-login-2`, also for a second session in the same project. A session keeps its name until it ends.
- **`--name` chooses one.** It is an error if another session has it.
- **Names consist of lowercase letters, digits and hyphens**, because they become [names in the
  browser](networking.md#names-in-the-browser). The name of a folder is converted.
- **It never shows the arguments of a command.** They can contain prompts or secrets.
- **It changes nothing**, and shows no sessions that have crashed.
- **An [exclusive](networking.md#exclusive-ports) port has no address with a name.**
- **Ports look like on the command line** of `hotdesk forward`: `3000`, or `8080:3000` if the host uses another one. A
  question mark means that the session does not say it.
- **What cannot be read is no obstacle**, neither for the list, which mentions it, nor for a start.
- **A session appears when its VM starts.** The VM that prepares a dev shell is no session.

`hotdesk forward` is described in [networking](networking.md#ports-on-the-host).

### Doctor

`hotdesk doctor` does the checks of a start without starting anything, and shows all results together. A start ends
with the first problem.

- **It covers a session in the current folder**, with every profile that is enabled: whether the computer can run VMs,
  the files with settings, everything that they name, and whether an agent could change them. Options and variables
  have the same effect as for a session.
- **What would stop a session is a problem**, and what a session only mentions or ignores is a warning. Only problems
  make the command fail.
- **A profile that is not allowed in the current folder is no problem**, because the user wants it that way. Neither is
  a setting of that profile that only conflicts with this folder. The same goes for a computer without
  [KVM in the VM](extensions.md#kvm) or [Rosetta](extensions.md#rosetta), unless the configuration requires it.
- **It says if something can be cleaned up**, how much space that would free at most, and with which command: caches and Docker
  images of projects and worktrees that no longer exist, and answers about such projects. Caches can share space with each other.
  This is only a hint, neither a problem nor a warning.
- **It finds what is left of sessions that have crashed.** If only files are left, this is a hint. If a VM still runs without
  its hotdesk, this is a warning, because it uses memory. The next start of any session removes both. A VM that the
  operating system [cannot end](vm-runtime.md#the-end-of-a-session) is a warning of its own. It also mentions
  sessions that run but do not appear in the [list](#running-sessions), such as those of an older hotdesk,
  and what it cannot read.
- **It says if a session runs but does not answer**, which is a warning, and if a port in the configuration is already used,
  by which session or that it is another program, and which port the next session would get instead. That is only a hint.
- **It warns about names that do not lead to their session** with the port that the server has in the VM, because another
  program or an older hotdesk has it, and says which address works.
- **It changes nothing and asks nothing**, and shows no secrets.
- **It looks at what makes a session useless although it starts:** too little disk space for hotdesk's own data, and a server
  for the agent's API that cannot be reached. These are warnings, because both can change at any time, for example on a
  train or without a VPN. It only opens a connection to the server that the profile uses, as a VM would, and sends nothing.
  It waits for a few seconds at most. Servers of cloud providers are not checked.
- **It says for each profile whether there is a login**, but not whether it still works. None is no mistake, because the
  user can log in inside the VM. It never looks into the macOS Keychain, which could ask for permission and does not help
  in a VM. If hotdesk cannot use Claude's settings, it says nothing about the login and the server, because the settings
  can decide about both.
- **It cannot find everything.** What only shows up while the VM or the dev shell is prepared is still found at a start.
- **It is also useful outside of a project**, for example in the home folder, where no session starts. It says so, which
  is no problem, and still checks everything that does not depend on a project.
- **Some mistakes hide others.** Only the first one in each file is shown if the file cannot be understood, and what
  depends on the files is not checked then. A mistake that belongs to no single entry, such as too many variables, can
  also hide some. What is shown is right, even if it is not everything.

`hotdesk doctor --config FILE` only checks what is in this file, as a [global file](configuration.md#global-file). A
project's file can be checked in the same way. The result does not depend on the computer, the environment or the
current folder, and it does not matter whether something that the file names exists. A configuration can therefore be
checked where it is built, also for another computer. It finds what is wrong on every computer, and nothing that is only
wrong on some.

### Names

Profiles and commands share one namespace. A profile cannot have the name of a command.

## Options

The most useful ones set memory and CPUs, add a folder (writable or read-only), choose
the dev shell, or force it to be prepared again.

`--add-dir FOLDER` can be repeated. `:ro` at the end makes the folder read-only. If the same folder
is added both ways, it is writable.

`--dev-shell` takes the name of a shell in the project's flake, a folder, or `FOLDER#NAME`. A folder
contains a slash or is `.`, `..` or `~`, so `./tools` is a folder and `tools` a name. `none` means the
plain system. `HOTDESK_DEV_SHELL` sets the same for all runs, and the option wins.
`--refresh-dev-shell` prepares the shell again.

`--kvm` lets programs in the VM run VMs of their own, `--rosetta` lets a VM on a Mac run programs for Intel and AMD
processors, and `--docker` lets programs in the VM use Docker, all for this session only. Every
[extension](extensions.md#what-one-may-do) has such an option with its name.

## Shells and profiles

_Milestone "Profiles"._ `--profile NAME` opens the shell in the environment of a profile, with its login and
variables. The same limits apply as for the agent. With `config`, it shows the settings of the profile. Everything
else refuses the option.

**Without it, a shell gets no login, no state and no variables of any agent**, so nobody uses the wrong account by
accident. This also holds for variables that a file sets by their name, and hotdesk says which ones it leaves out.
The user can still log in by hand there.

## Completion

Completion for bash, fish and zsh covers commands, options, the profiles that are enabled, project groups,
and running VMs where a command expects one. It is part of the package, and the Nix build
installs it.

The shell asks hotdesk each time, so a new profile is there at once. If the configuration has a mistake, only the
names in it are missing.
