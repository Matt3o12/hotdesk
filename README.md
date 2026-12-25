# hotdesk

Runs a coding agent in a throwaway Linux VM that has your project's own tools.

```sh
cd ~/project/main
hotdesk claude
```

The agent sits down at a clean desk, works on your files, and leaves. The VM is
deleted afterwards. Your project folder, the agent's own state and the caches
stay.

**Status:** early development. `hotdesk claude` and `hotdesk shell` open in a new VM that sees
the project, has a network, and brings the tools of the project's Nix dev shell. Downloads and build output
can be kept in caches. Settings come from a file for the user and one for the project. Profiles separate several
accounts, and can be limited to some projects. `hotdesk list` shows the running sessions. A
[module](specs/configuration.md#nix-modules) for Home Manager installs and configures hotdesk.

## Goals

- **Fast.** Starting an agent in a VM should feel like starting it directly.
- **Disposable.** No VM outlives its session, and several can run side by side.
- **Your project's tools.** hotdesk enters the project's normal Nix dev shell. The
  project needs nothing that is specific to hotdesk.
- **Easy to extend.** Caches and integrations are switched on per project.

It runs on Macs with Apple silicon, and on ARM computers with Linux and KVM. Claude Code is the first supported
agent.

## Specs

Start with the [overview](specs/overview.md). It also lists the milestones.

| Spec                                              | Covers                                    |
| ------------------------------------------------- | ----------------------------------------- |
| [overview](specs/overview.md)                     | Principles, trust model, milestones       |
| [cli](specs/cli.md)                               | Commands, profiles, completion            |
| [vm-runtime](specs/vm-runtime.md)                 | Life of a VM, mounts, terminal, platforms |
| [vm-kernel](specs/vm-kernel.md)                   | The kernel                                |
| [vm-image](specs/vm-image.md)                     | The Debian system                         |
| [dev-shells](specs/dev-shells.md)                 | Finding and preparing the project's tools |
| [storage](specs/storage.md)                       | What outlives a VM                        |
| [configuration](specs/configuration.md)           | Config files and overrides                |
| [host-configuration](specs/host-configuration.md) | What the VM takes over from the user, Git |
| [agent-runtimes](specs/agent-runtimes.md)         | Claude Code, and other agents later       |
| [networking](specs/networking.md)                 | How a VM reaches the network              |
| [testing](specs/testing.md)                       | Levels of tests and what they promise     |
| [extensions](specs/extensions.md)                 | Optional features such as compiler caches |

The [boot time findings](docs/boot-time-findings.md) and the [nested VM findings](docs/nested-vm-findings.md)
explain why some of these decisions were made.

## Development

Everything needed comes from the flake:

```sh
nix develop      # Rust toolchain and formatters, on a Mac also vfkit
nix fmt          # format all files
nix flake check  # formatting, lints, unit tests and the specs
nix run . -- --help
nix run .#e2e    # end-to-end tests, which start real VMs on this computer
```

The VM's kernel and image need an aarch64-linux builder:

```sh
nix build .#packages.aarch64-linux.vm-kernel
nix build .#packages.aarch64-linux.vm-image
```

The package sets the first three of these variables unless they are set already. A command built with Cargo needs
the first two, and finds the programs, including `hotdesk-connect`, through `PATH` if there is no `HOTDESK_TOOLS`.

| Variable                                              | Meaning                                                                                                 |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `HOTDESK_KERNEL`                                      | The kernel's file                                                                                       |
| `HOTDESK_IMAGE`                                       | Folder with the image                                                                                   |
| `HOTDESK_TOOLS`                                       | Folder with the programs that hotdesk runs on the host                                                  |
| `HOTDESK_MEMORY`, `HOTDESK_CPUS`, `HOTDESK_DEV_SHELL` | Same values as for the options, which win                                                               |
| `HOTDESK_CONFIG`                                      | The [global file](specs/configuration.md#global-file). `~/.config/hotdesk/config.toml` if it is not set |
| `HOTDESK_CACHE_DIR`                                   | Where hotdesk stores its data. `~/.cache/hotdesk` if it is not set                                      |
| `HOTDESK_STATE_DIR`                                   | Where hotdesk remembers your answers. `~/.local/state/hotdesk` if it is not set                         |
| `HOTDESK_PROJECT_CONFIG`                              | The [project file](specs/configuration.md#project-file)                                                 |
| `HOTDESK_DOCTOR_SERVER`                               | For tests: what `hotdesk doctor` connects to instead of the usual address of Claude's API               |

## License

[MIT](LICENSE). Patches and configuration files that come from other projects keep their
own licenses, which are noted next to them.
