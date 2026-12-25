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
  such as Ctrl-C during the start ends it, it cleans up first.
- An unknown or disabled name is an error that lists the available profiles.

## Commands

| Command   | Purpose                                                      | Milestone       |
| --------- | ------------------------------------------------------------ | --------------- |
| `shell`   | Open a plain shell in the environment an agent would get     | First VM        |
| `config`  | Print the final configuration and where each value came from | Configuration   |
| `list`    | List running VMs                                             | Port forwarding |
| `forward` | Make a port of a running VM available on the host            | Port forwarding |
| `cache`   | Show and delete caches                                       | Simple cache    |

Everything after `shell` goes to the shell unchanged, so `hotdesk shell -c 'make test'` runs a
single command.

`hotdesk cache` lists the projects that have caches and the space they take. `hotdesk cache delete` deletes those
of the current project, or of the one in a given folder, which does not have to exist any more. Prepared dev
shells are not included.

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

## Completion

Completion for bash, fish and zsh covers commands, options, the profiles that are enabled,
and running VMs where a command expects one. It is part of the package, and the Nix build
installs it.

## Before there are profiles

`claude` is built in and always available. It arrives with the first VM, together with `shell`
and the options for memory and CPUs. The option for more folders follows with the mounts.
