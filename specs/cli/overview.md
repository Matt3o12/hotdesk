# Command line

`hotdesk` starts an agent in a fresh VM for the project in the current folder. Additional subcommands inspect
running sessions, manage configuration and stored data, and check the host environment.

```sh
hotdesk                              # start the default profile (Claude Code by default)
hotdesk claude                       # start Claude Code
hotdesk antigravity                  # start Antigravity
hotdesk --memory 8G claude --resume  # pass an option to hotdesk and another to Claude
hotdesk shell                        # open a shell in the same kind of VM
hotdesk list                         # show running sessions and what they use
```

Run `hotdesk --help` or `hotdesk COMMAND --help` for full usage details.

## Starting an agent

The first argument after any hotdesk options names a [profile](../configuration/profiles.md), which determines
which agent to start and how to configure it. The built-in profiles `claude` and `antigravity` are always
available unless disabled. Passing an unknown name fails with an error listing the available profiles. Profiles
can also have [short names](../configuration/profiles.md#short-names), such as `agy` for Antigravity. If you omit
the profile name, hotdesk starts the [default profile](../configuration/profiles.md#the-default-profile).

Options for hotdesk come before the profile name. Everything after it is passed to the agent unchanged.

The project is the Git worktree containing the current folder, or the current folder itself if it is not inside
a Git repository. A repository that covers the entire home folder (such as a dotfiles repo rooted at `~`) does
not count as a project.

## Commands

| Command    | Purpose                                                                                                           |
| ---------- | ----------------------------------------------------------------------------------------------------------------- |
| `shell`    | Open a [shell](shell.md) instead of an agent, or run a command                                                    |
| `exec`     | Run a command or a shell [in a running session](exec.md)                                                          |
| `list`     | Show running [sessions](sessions.md) and what they use                                                            |
| `forward`  | Forward a [port](../networking/forwarding/overview.md) from a running session to the host                         |
| `config`   | Show the resolved [configuration](../configuration/overview.md) and where each value came from                    |
| `storage`  | Inspect and delete [stored data](../storage/cleanup.md) on the host                                               |
| `state`    | Inspect and delete the [state](../agents/state.md) that agents keep for VMs only                                  |
| `projects` | Inspect and update what hotdesk [remembers about projects](../configuration/project-groups.md#changing-an-answer) |
| `update`   | [Update](../updates.md#updating-now) the VM's system and the installed agents now, or roll back the system        |
| `log`      | Inspect session and background [logs](logging.md)                                                                 |
| `doctor`   | [Check](doctor.md) the host and configuration without starting a VM                                               |

## Options

| Option                           | Meaning                                                                                                             |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `--memory`, `--cpus`             | Override the [VM size](../vm/overview.md#size)                                                                      |
| `--add-dir FOLDER`               | [Mount an extra host folder](../vm/mounts.md#other-folders) (repeatable; append `:ro` for read-only)                |
| `--dev-shell SHELL`              | Use a different [dev shell](../dev-shells/overview.md#choosing-a-shell), or `none`                                  |
| `--refresh-dev-shell`            | [Prepare the dev shell again](../dev-shells/refreshing.md#refreshing-manually) before the session starts            |
| `--docker`, `--kvm`, `--rosetta` | Enable an [extension](../extensions/overview.md)                                                                    |
| `--accept-project-files`         | Accept the [project files](../configuration/project-files.md#without-a-terminal) for one session without a question |
| `--name NAME`                    | Set the [session name](sessions.md#names)                                                                           |
| `--profile NAME`                 | Use a profile [for a shell](shell.md#with-a-profile), or inspect its resolved settings with `config`                |

Command-line options apply to a single session and take precedence over all
[configuration sources](../configuration/overview.md#sources).

## Dialogs

When hotdesk needs a decision from you, it asks in the terminal. [Dialogs](dialogs.md) describes how.

## Exit status

hotdesk exits with the agent's exit status. If hotdesk itself fails, it reports the error and exits with `1`,
or `2` for invalid command-line usage. Pressing Ctrl+C during startup cleans up and exits.
[Ending a session](../vm/ending.md) describes how Ctrl+C behaves once the session is running.

## Logging

hotdesk [logs](logging.md) what it does so you can diagnose issues afterwards, including work that runs in the
background.

## Completion

The package ships shell completions for bash, fish, and zsh. Completions cover commands, options, and dynamic
names such as profiles, project groups, running sessions, and shared cache keys. Newly added profiles appear
immediately. If the configuration file has an error, completions still work, omitting only the names defined
in the file.
