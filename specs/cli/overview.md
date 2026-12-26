# Command line

`hotdesk` starts an agent in a new VM for the project in the current folder. A few more commands show and
check what hotdesk does.

```sh
hotdesk claude                       # start Claude Code
hotdesk --memory 8G claude --resume  # with an option for hotdesk and one for Claude
hotdesk shell                        # open a shell in the same kind of VM
hotdesk list                         # show the running sessions
```

`hotdesk --help` and `hotdesk COMMAND --help` describe every detail.

## Starting an agent

The word after `hotdesk` names a [profile](../configuration/profiles.md), which says which agent to start and
with which settings. `claude` always exists unless the user has disabled it. An unknown name is an error that
lists the profiles.

Options for hotdesk come before the profile. Everything after it goes to the agent unchanged.

The project is the Git worktree that contains the current folder. Without Git, it is the current folder
itself. A repository that contains the whole home folder, for example with dotfiles, does not count.

## Commands

| Command    | Purpose                                                                                                   |
| ---------- | --------------------------------------------------------------------------------------------------------- |
| `shell`    | Open a [shell](shell.md) instead of an agent                                                              |
| `list`     | Show the running [sessions](sessions.md)                                                                  |
| `forward`  | Make a [port](../networking/forwarding/overview.md) of a running session available on the host            |
| `config`   | Show the final [configuration](../configuration/overview.md) and where each value comes from              |
| `cache`    | Show and delete what is [kept for projects](../storage/cleanup.md)                                        |
| `projects` | Show and change to which [group](../configuration/project-groups.md#changing-an-answer) a project belongs |
| `doctor`   | [Check](doctor.md) the computer and the configuration without starting a VM                               |

## Options

| Option                           | Meaning                                                                                                     |
| -------------------------------- | ----------------------------------------------------------------------------------------------------------- |
| `--memory`, `--cpus`             | The [size of the VM](../vm/overview.md#size)                                                                |
| `--add-dir FOLDER`               | [Mount another folder](../vm/mounts.md#other-folders). Can be repeated. `:ro` at the end makes it read-only |
| `--dev-shell SHELL`              | Use another [dev shell](../dev-shells/overview.md#choosing-a-shell), or `none`                              |
| `--refresh-dev-shell`            | [Prepare the dev shell again](../dev-shells/preparing.md#when-a-shell-is-prepared-again)                    |
| `--docker`, `--kvm`, `--rosetta` | Switch on an [extension](../extensions/overview.md)                                                         |
| `--name NAME`                    | Choose the [name of the session](sessions.md#names)                                                         |
| `--profile NAME`                 | Use a profile [for a shell](shell.md#with-a-profile), or show its settings with `config`                    |

They count for one session and win over the [configuration](../configuration/overview.md#sources).

## Exit status

The exit status is that of the agent. If hotdesk itself fails, it says so and returns 1, or 2 if it does not
understand the command line. Ctrl-C during the start ends hotdesk after it has cleaned up.
[Ending a session](../vm/ending.md) describes what Ctrl-C does later.

## Completion

The package contains completion for bash, fish and zsh. It knows commands, options and the names that exist,
such as profiles, groups, sessions and the keys of shared caches. A new profile is there at once. If the
configuration has a mistake, only the names in it are missing.
