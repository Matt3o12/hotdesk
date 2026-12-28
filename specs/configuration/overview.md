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
4. The [project file](#project-file), for project-specific settings
5. Environment variables: `HOTDESK_MEMORY`, `HOTDESK_CPUS`, and `HOTDESK_DEV_SHELL`
6. Command-line [options](../cli/overview.md#options)

Both config files accept the same settings, except that profiles and project groups are only allowed in the
global file.

### Global file

hotdesk reads `~/.config/hotdesk/config.toml`, or the path given by `HOTDESK_CONFIG`. The default file is
optional, but a path specified via `HOTDESK_CONFIG` must exist. On Nix systems, the
[Home Manager module](home-manager.md) can generate this file.

### Project file

A project configuration file is pointed to by `HOTDESK_PROJECT_CONFIG`, for example via a project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/code/my-project.hotdesk.toml
```

The file must live outside the project (for example, alongside its folder). hotdesk never searches for a
configuration file inside the project itself, because an agent can write there.

## Protection against agents

If an agent could edit a configuration file, it could grant the next VM access to more of the host. hotdesk
therefore refuses to start if any configuration file lies inside a worktree of the repository, inside the state
folder of any [profile](profiles.md), or inside any other folder writable by the VM. Symlinks along the path to
a configuration file are checked the same way.

This applies even when the global file does not exist yet, because an agent could create it. To work on
`~/.config` itself, point `HOTDESK_CONFIG` to a file outside it (an empty file is fine).

hotdesk does not know which other folders sessions of another project can write to—or could write to
[earlier](../host-configuration/files.md#links). If a configuration file lives in one of those folders, an agent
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

| Setting                                     | Meaning                                                                                        |
| ------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| `memory`, `cpus`                            | [VM size](../vm/overview.md#size)                                                              |
| `dev-shell`                                 | [Dev shell](../dev-shells/overview.md#choosing-a-shell) to use                                 |
| `[mounts]`                                  | Extra [host folders](../vm/mounts.md#other-folders) to mount                                   |
| `[files]`                                   | [Host files](../host-configuration/files.md) to copy into the VM                               |
| `[env]`                                     | [Environment variables](../host-configuration/variables.md)                                    |
| `[git]`                                     | [Git settings](../host-configuration/git.md) inside the VM                                     |
| `[caches]`                                  | Folders [persisted across sessions](../storage/caches/overview.md)                             |
| `[ports]`                                   | VM [ports](../networking/forwarding/overview.md) forwarded to the host                         |
| `[paste]`                                   | Folders whose files can be [pasted](../vm/pasting.md#which-files-can-be-pasted) without asking |
| `[dialogs]`                                 | How [dialogs](../cli/dialogs.md#answering) behave during a session                             |
| `[docker]`, `[kvm]`, `[rosetta]`, `[cargo]` | [Extensions](../extensions/overview.md)                                                        |
| `[nix.caches]`                              | Extra Nix [binary caches](../extensions/nix.md#binary-caches)                                  |
| `[profiles]`                                | [Agent profiles and accounts](profiles.md) (global file only)                                  |
| `[project-groups]`                          | [Where profiles are allowed to run](project-groups.md) (global file only)                      |
