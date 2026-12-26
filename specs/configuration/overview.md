# Configuration

hotdesk works without any configuration. A file is useful for what a project always needs, such as more memory
or a folder that survives a session, and for using several accounts.

```toml
memory = "8G"

[mounts]
notes = "~/notes"

[caches]
cargo-registry = "~/.cargo/registry"

[docker]
enable = true
```

`hotdesk config` shows the final configuration and where each value comes from.
[`hotdesk doctor`](../cli/doctor.md) also checks whether everything in it exists and fits together.
`hotdesk config` never shows a value that is read from a file or passed on from the host.

## Sources

Later sources win:

1. The defaults of hotdesk
2. The [global file](#global-file), for everything that belongs to the user or the computer
3. The [profile](profiles.md) that was started, which is a part of the global file
4. The [project file](#project-file), for what one project needs
5. The variables `HOTDESK_MEMORY`, `HOTDESK_CPUS` and `HOTDESK_DEV_SHELL`
6. [Options](../cli/overview.md#options) on the command line

Both files accept the same settings, except that profiles and project groups are only possible in the global
file.

### Global file

This is `~/.config/hotdesk/config.toml`, or the file that `HOTDESK_CONFIG` names. The usual one does not have
to exist, but a file that a variable names does. The module for [Home Manager](home-manager.md) can write it.

### Project file

The project file is named by the variable `HOTDESK_PROJECT_CONFIG`, for example in the project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/Development/my-project/hotdesk.toml
```

The file has to be outside of the project, for example next to its worktrees. hotdesk does not search for one
in the project, because an agent can write there.

## Protection against agents

An agent that could change the configuration could give the next VM access to more of the host. hotdesk
therefore refuses to start if one of the files is in a worktree of the repository, in the state of any
[profile](profiles.md), or in anything else that the VM can write to. Links on the way to a file count as well.

This also holds for a global file that does not exist, because an agent could create it. To work on
`~/.config` itself, the user has to name a file elsewhere with `HOTDESK_CONFIG`. It can be empty.

hotdesk does not know which other folders the sessions of another project can write to, or could write to
[earlier](../host-configuration/files.md#links). If a file is in one of them, an agent may have changed it.

## Rules

Everything in a list has a name, such as `notes` above. Entries with different names add up. If a more
specific source uses the same name, its entry replaces the other one completely, and `false` switches it off:

```toml
[mounts]
notes = false
```

Relative paths start at the file that contains them, except for those of
[caches](../storage/caches/overview.md). `~` is the home folder. An unknown setting is an error.

## All settings

| Setting                          | Meaning                                                                                |
| -------------------------------- | -------------------------------------------------------------------------------------- |
| `memory`, `cpus`                 | The [size of the VM](../vm/overview.md#size)                                           |
| `dev-shell`                      | The [dev shell](../dev-shells/overview.md#choosing-a-shell)                            |
| `[mounts]`                       | [Folders of the host](../vm/mounts.md#other-folders)                                   |
| `[files]`                        | Copies of [files of the host](../host-configuration/files.md)                          |
| `[env]`                          | [Variables](../host-configuration/variables.md)                                        |
| `[git]`                          | What the VM gets of [Git](../host-configuration/git.md)                                |
| `[caches]`                       | Folders that are [kept for later sessions](../storage/caches/overview.md)              |
| `[ports]`                        | [Ports](../networking/forwarding/overview.md) of the VM that are available on the host |
| `[docker]`, `[kvm]`, `[rosetta]` | [Extensions](../extensions/overview.md)                                                |
| `[nix.caches]`                   | [Binary caches](../extensions/nix.md#binary-caches) for Nix                            |
| `[profiles]`                     | [Agents and accounts](profiles.md). Only in the global file                            |
| `[project-groups]`               | [Which profile may start where](project-groups.md). Only in the global file            |
