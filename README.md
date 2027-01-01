# hotdesk

Runs a coding agent in a throwaway Linux VM that has your project's own tools.

```sh
cd ~/project/main
hotdesk claude
```

The agent sits down at a clean desk, works on your files, and leaves. The VM is
deleted afterwards. Your project folder, the agent's own state and the caches
stay.

> [!WARNING]
> hotdesk is in active development and not ready for general use. Anything can change without notice.

`hotdesk claude`, `hotdesk antigravity` and `hotdesk shell` open in a new VM that sees the project, has a network, and
brings the tools of the project's Nix dev shell.

- Caches, Docker images and what Nix builds can be kept for later sessions.
- Docker, VMs in the VM, and programs for Intel and AMD processors on a Mac are switched on when a project needs them.
- Servers in a VM can be opened from the host, with `hotdesk forward` or the configuration.
- On a Mac, images and files can be pasted into a session with Ctrl+V.
- Profiles separate several accounts, and can be limited to some projects.
- An agent can keep its conversations and what it changes for VMs only, so that the agent on the host never sees them.
- `hotdesk exec` opens another shell in a running session, for example to look around while an agent works.
- `hotdesk list` shows the running sessions and what they use, and `hotdesk doctor` finds what is wrong with the computer or the configuration.
- A [module](specs/configuration/home-manager.md) for Home Manager installs and configures hotdesk.

The network is not restricted yet: a VM reaches everything that your computer can reach. See the
[trust model](specs/overview.md#trust-model).

## Goals

- **Fast.** Starting an agent in a VM should feel like starting it directly.
- **Disposable.** No VM outlives its session, and several can run side by side.
- **Your project's tools.** hotdesk enters the project's normal Nix dev shell. The
  project needs nothing that is specific to hotdesk.
- **Easy to extend.** Caches and integrations are switched on per project.

It runs on Macs with Apple silicon, and on ARM64 and x86_64 computers with Linux and KVM. The supported agents are
Claude Code and Google's Antigravity.

## Installation

hotdesk is installed with Nix, with flakes turned on. The `stable` branch only gets new features occasionally, but
[updates of its packages](specs/updates.md#new-versions-of-hotdesk) all the time. Development happens on `main`, whose README
can describe more than `stable` has.

Add the [binary cache](specs/vm/image.md#binary-cache) to your Nix configuration first, and activate that. Without it, Nix
builds the VM's kernel and image itself, which needs an aarch64-linux builder on a Mac. Do not let hotdesk follow another
nixpkgs: the cache does not help then, and the image is only tested with its own.

With [Home Manager](specs/configuration/home-manager.md), add the flake to your inputs:

```nix
inputs.hotdesk.url = "github:Matt3o12/hotdesk/stable";
```

Then import the module and switch hotdesk on. Home Manager only knows `inputs` if you pass it on, with
`extraSpecialArgs = { inherit inputs; };`:

```nix
imports = [ inputs.hotdesk.homeModules.default ];
programs.hotdesk.enable = true;
```

If Home Manager also installs Claude Code or Antigravity, sessions use
[the same version](specs/configuration/home-manager.md#claude-code), for which a Mac needs a Linux builder. With
`programs.hotdesk.claude.package = null;`, or the same for `antigravity`, hotdesk downloads the agent instead.

Once that is active, `hotdesk doctor` says whether everything is ready. The first session downloads the agent and prepares the
project's dev shell, which can take minutes.

To try it without installing it:

```sh
nix run github:Matt3o12/hotdesk/stable -- claude
```

## Specs

Start with the [overview](specs/overview.md). It explains the terms and the trust model, says what exists and what is planned,
and [leads to the specs of each area](specs/overview.md#what-exists).

The [boot time findings](docs/boot-time-findings.md) and the [nested VM findings](docs/nested-vm-findings.md)
explain why some of these decisions were made.

## Development

Everything needed comes from the flake:

```sh
nix develop      # Rust toolchain, Python for the tests and formatters
nix fmt          # format all files
nix flake check  # formatting, lints, unit tests and the specs
nix run . -- --help
nix run .#e2e    # end-to-end tests, which start real VMs on this computer
nix run .#e2e -- --smoke  # only the most important ones
nix run .#update # newer nixpkgs and Debian packages, only changes files
```

The VM's kernel and image need a Linux builder with the architecture of the VM, which is `aarch64-linux` for Macs:

```sh
nix build .#packages.aarch64-linux.vm-kernel
nix build .#packages.aarch64-linux.vm-image
```

All of this also works in a VM of hotdesk, which can build the kernel and the image itself. Only the end-to-end tests need a
computer that can run [VMs in a VM](specs/extensions/kvm.md#requirements). [`hotdesk.toml`](hotdesk.toml) gives the VM
enough memory for it, and turns on KVM and a cache for Cargo. To change something only for yourself, create a
`hotdesk.local.toml`, for example with more memory:

```toml
memory = "16G"
```

The package sets `HOTDESK_KERNEL` and `HOTDESK_TOOLS` unless they are set already, and knows its own image. A
command built with Cargo needs the first two, and finds the programs, including `hotdesk-connect`, through `PATH` if there is no `HOTDESK_TOOLS`.

| Variable                                              | Meaning                                                                                                             |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `HOTDESK_KERNEL`                                      | The kernel's file                                                                                                   |
| `HOTDESK_IMAGE`                                       | Folder with an image of your own, which hotdesk does not [update](specs/updates.md)                                 |
| `HOTDESK_TOOLS`                                       | Folder with the programs that hotdesk runs on the host                                                              |
| `HOTDESK_MEMORY`, `HOTDESK_CPUS`, `HOTDESK_DEV_SHELL` | Same values as for the options, which win                                                                           |
| `HOTDESK_CONFIG`                                      | The [global file](specs/configuration/overview.md#global-file). `~/.config/hotdesk/config.toml` if it is not set    |
| `HOTDESK_CACHE_DIR`                                   | Where hotdesk stores its data. `~/.cache/hotdesk` if it is not set                                                  |
| `HOTDESK_STATE_DIR`                                   | Where hotdesk remembers your answers. `~/.local/state/hotdesk` if it is not set                                     |
| `XDG_CACHE_HOME`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME` | They [replace](specs/storage/overview.md#other-folders) `~/.cache`, `~/.local/state` and `~/.config` in these three |
| `HOTDESK_PROJECT_CONFIG`                              | A file to use instead of the project's [`hotdesk.toml`](specs/configuration/project-files.md)                       |
| `HOTDESK_LOCAL_CONFIG`                                | A file to use instead of the project's `hotdesk.local.toml`                                                         |
| `HOTDESK_DOCTOR_SERVER`                               | For tests: what `hotdesk doctor` connects to instead of the usual addresses of the agents' APIs                     |
| `HOTDESK_CLAUDE_SERVER`                               | For tests: where hotdesk downloads Claude Code instead of the vendor's server                                       |
| `HOTDESK_CLAUDE_KEY`                                  | For tests: a file with the public key that signs these downloads                                                    |
| `HOTDESK_DEBIAN_SERVER`                               | For tests: where security updates come from instead of Debian's servers                                             |
| `HOTDESK_DEBIAN_KEY`                                  | For tests: a file with the public key that signs them                                                               |
| `HOTDESK_ANTIGRAVITY_SERVER`                          | For tests: where hotdesk downloads Antigravity instead of Google's servers                                          |

## License

[MIT](LICENSE). Patches and configuration files that come from other projects keep their
own licenses, which are noted next to them.
