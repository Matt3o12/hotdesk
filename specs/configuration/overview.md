# Configuration

hotdesk works out of the box without any configuration. A configuration file is useful when a project always
needs extra resources (such as more memory or persistent caches), or when you use multiple agent accounts.

```toml
memory = "8G"

[mounts]
notes = "~/notes"

[caches]
cargo-registry = "~/.cargo/registry"

[docker]
enable = true
```

`hotdesk config` prints the resolved configuration and where each value came from. It never prints values read
from files or forwarded from the host environment. [`hotdesk doctor`](../cli/doctor.md) also verifies that
configured paths exist and that settings are consistent.

## Sources

Configuration is merged from lowest to highest precedence:

1. Built-in defaults
2. The [global file](#global-file), for user-wide or machine-wide settings
3. The selected [profile](profiles.md), defined in the global file
4. The [project files](project-files.md), for project-specific settings, first the shared and then your own
5. Environment variables: `HOTDESK_MEMORY`, `HOTDESK_CPUS`, and `HOTDESK_DEV_SHELL`
6. Command-line [options](../cli/overview.md#options)

All these files accept the same settings, except that profiles, project groups, the
[editor](../vm/editor.md#choosing-the-editor), `image-updates`, `return-memory`, and
`default-profile` are only allowed in the global file.

### Global file

hotdesk reads `~/.config/hotdesk/config.toml`, or `hotdesk/config.toml` in `XDG_CONFIG_HOME` if that is
[set](../storage/overview.md#other-folders). `HOTDESK_CONFIG` names another file and wins over both. The usual file is
optional, but a path specified via `HOTDESK_CONFIG` must exist. On Nix systems, the
[Home Manager module](home-manager.md) can generate this file.

### Project files

A project can contain a `hotdesk.toml` for everybody and a `hotdesk.local.toml` for you alone. Either can also be in
another place. hotdesk asks you to [accept them](project-files.md#accepting-the-files) before it uses them for the first time
and after each change.

## Protection against agents

If an agent could edit a configuration file, it could grant the next VM access to more of the host. hotdesk
therefore refuses to start if the global file lies inside a worktree of the repository, inside the state
folder of any [profile](profiles.md), or inside any other folder writable by the VM. Symlinks along the path to
it are checked the same way. [Project files](project-files.md) may be in such a folder, because you accept every change.

This applies even when the global file does not exist yet, because an agent could create it. To work on
`~/.config` itself, point `HOTDESK_CONFIG` to a file outside it (an empty file is fine).
An agent can then also create or change `~/.config/hotdesk/config.toml`, so check that file before you start hotdesk
without the variable again.

hotdesk does not know which other folders sessions of another project can write to—or could write to
[earlier](../host-configuration/files.md#links). If the global file lives in one of those folders, an agent
there may have modified it.

## Rules

Map-style sections use named entries (such as `notes` above). Entries with different names merge across
sources. When a higher-precedence source uses the same name, it replaces that entry completely; setting an
entry to `false` disables it:

```toml
[mounts]
notes = false
```

Relative paths are resolved relative to the configuration file that defines them, except for
[cache paths](../storage/caches/overview.md). `~` expands to the user's home folder. Unknown settings are an
error.

## All settings

| Setting                                     | Meaning                                                                                            |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| `memory`, `cpus`                            | [VM size](../vm/overview.md#size)                                                                  |
| `return-memory`                             | Whether a VM on Linux [gives memory back](../vm/overview.md#giving-memory-back) (global file only) |
| `image-updates`                             | [Daily updates](../updates.md#the-system-of-the-vms) of the VM's system (global file only)         |
| `dev-shell`                                 | [Dev shell](../dev-shells/overview.md#choosing-a-shell) to use                                     |
| `dev-shell-refresh`                         | When to [update the dev shell](../dev-shells/refreshing.md)                                        |
| `[mounts]`                                  | Extra [host folders](../vm/mounts.md#other-folders) to mount                                       |
| `[files]`                                   | [Host files](../host-configuration/files.md) to copy into the VM                                   |
| `[env]`                                     | [Environment variables](../host-configuration/variables.md)                                        |
| `[git]`                                     | [Git settings](../host-configuration/git.md) inside the VM                                         |
| `[caches]`                                  | Folders [persisted across sessions](../storage/caches/overview.md)                                 |
| `[ports]`                                   | VM [ports](../networking/forwarding/overview.md) forwarded to the host                             |
| `[paste]`                                   | [Pasting](../vm/pasting.md) images and files                                                       |
| `[editor]`                                  | [Your editor](../vm/editor.md) for programs in the VM (global file only)                           |
| `[dialogs]`                                 | How [dialogs](../cli/dialogs.md#answering) behave during a session                                 |
| `[docker]`, `[kvm]`, `[rosetta]`, `[cargo]` | [Extensions](../extensions/overview.md)                                                            |
| `[nix.caches]`                              | Extra Nix [binary caches](../extensions/nix.md#binary-caches)                                      |
| `default-profile`                           | [Profile started](profiles.md#the-default-profile) when none is named (global file only)           |
| `[profiles]`                                | [Agent profiles and accounts](profiles.md) (global file only)                                      |
| `[project-groups]`                          | [Where profiles are allowed to run](project-groups.md) (global file only)                          |
